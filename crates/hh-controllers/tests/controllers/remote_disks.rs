// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks that a different emulator has.

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::{ConfigurationError, DiskServer};
use hh_devices::disk::block::BlockModel;
use hh_devices::disk::create::{NewBlockDisk, NewDisk};
use hh_devices::disk::model::DiskType;

use crate::support::{Bench, End, GOOD, Step, TestFile, guest, jump, read, write};

/// A machine whose disk is available to other machines.
struct Owner {
    machine: Bench,
    /// The address of the disk.
    address: String,
    server: DiskServer,
    _file: TestFile,
}

impl Owner {
    /// Makes the machine with a new disk.
    ///
    /// - `name`: a name that no other test uses.
    /// - `device_type`: the type of the disk. `9336` has blocks.
    /// - `options`: the arguments after the file.
    fn new(name: &str, device_type: &str, options: &[&str]) -> Self {
        // The test file removes the disk at the end.
        let file = TestFile::new(&format!("remote-{name}-{device_type}"), &[]);
        std::fs::remove_file(file.path()).unwrap();
        let path = std::path::Path::new(file.path());
        match BlockModel::named(device_type) {
            Some(model) => NewBlockDisk { blocks: 1000, ..NewBlockDisk::new(model, "TEST01") }
                .create(path)
                .unwrap(),
            None => {
                let number = u16::from_str_radix(device_type, 16).unwrap();
                let disk_type = DiskType::with_cylinders(number, 2).unwrap();
                NewDisk { cylinders: 2, ..NewDisk::new(disk_type, "TEST01") }.create(path).unwrap();
            }
        }
        let server = DiskServer::default();
        let port = server.open("127.0.0.1:0").unwrap().unwrap();
        let arguments = [&[file.path()], options].concat();
        let machine = Bench::with_disks(device_type, &arguments, 1, &server).unwrap();
        Self { machine, address: format!("127.0.0.1:{port}"), server, _file: file }
    }
}

/// Makes the steps that find the record 3 of the first track, which is the label of the disk.
///
/// - `last`: the command for the record.
fn label(last: Step) -> Vec<Step> {
    vec![write(0x07, &[0; 6]), write(0x31, &[0, 0, 0, 0, 3]), jump(1), last]
}

#[test]
fn two_machines_use_one_disk() {
    let owner = Owner::new("share", "3390", &["cu=3990-6", "ser=000000012345"]);
    let other = Bench::new("3390", &[&owner.address, "comp=3"]);
    for command in [0xE4, 0x64, 0xFA] {
        let count = if command == 0xFA { 256 } else { 24 };
        let properties = [&owner.machine, &other].map(|machine| {
            let end = machine.run(&[read(command, count).quiet()]);
            assert!(!end.unit.contains(UnitStatus::UNIT_CHECK), "{command:02X}");
            machine.data(0, usize::from(count))
        });
        assert_eq!(properties[0], properties[1], "{command:02X}");
    }
    for (machine, next, text) in
        [(&owner.machine, &other, "VOL1TEST02"), (&other, &owner.machine, "VOL1TEST03")]
    {
        let data = [guest(text), vec![0x40; 70]].concat();
        assert_eq!(machine.run(&label(write(0x05, &data))), GOOD);
        assert_eq!(next.run(&label(read(0x06, 80))), GOOD);
        assert_eq!(next.data(3, 10), guest(text));
    }
}

#[test]
fn a_machine_can_reserve_the_disk() {
    for (device_type, first) in [("3390", read(0x04, 24)), ("9336", read(0x04, 24))] {
        let owner = Owner::new("reserve", device_type, &[]);
        let other = Bench::new(device_type, &[&owner.address]);
        assert_eq!(other.run(&[read(0xB4, 32).quiet()]).unit, UnitStatus::COMPLETE);
        owner.machine.start(std::slice::from_ref(&first));
        std::thread::sleep(std::time::Duration::from_millis(50));
        // The disk stays with its machine between the channel programs.
        assert_eq!(other.run(std::slice::from_ref(&first)).unit, UnitStatus::COMPLETE);
        assert_eq!(other.run(&[read(0x94, 32).quiet()]).unit, UnitStatus::COMPLETE);
        assert_eq!(owner.machine.status().unit, UnitStatus::COMPLETE);
    }
}

#[test]
fn a_disk_with_blocks_has_the_same_properties() {
    let owner = Owner::new("blocks", "9336", &[]);
    let other = Bench::new("9336", &[&owner.address]);
    for machine in [&owner.machine, &other] {
        assert_eq!(machine.run(&[read(0x02, 512), read(0xE4, 7), read(0x64, 32)]), GOOD);
    }
    for index in 0..3 {
        assert_eq!(owner.machine.data(index, 7), other.data(index, 7));
    }
    assert!(other.panel.describe().contains("[1000 blocks]"));
}

#[test]
fn the_program_gets_an_error_if_the_server_stops() {
    let owner = Owner::new("stop", "3390", &[]);
    let other = Bench::new("3390", &[&owner.address]);
    owner.server.close();
    let failed = End { unit: UnitStatus::FAILED, channel: ChannelStatus(0), ..GOOD };
    assert_eq!(other.run(&label(read(0x06, 80))).unit, failed.unit);
    assert_eq!(other.sense(1), [0x10]);
}

#[test]
fn the_configuration_can_be_wrong() {
    let tracks = Owner::new("wrong", "3390", &["cu=3990-3"]);
    let blocks = Owner::new("wrong", "9336", &[]);
    for (name, arguments) in [
        ("3380", &[&*tracks.address][..]),
        ("3390", &[&tracks.address, "cu=3990-6"]),
        ("3390", &[&tracks.address, "sf=shadow"]),
        ("3390", &[&tracks.address, "comp=10"]),
        ("9336", &[&blocks.address, "comp=x"]),
    ] {
        let error = Bench::configure(name, arguments).err().unwrap();
        assert!(matches!(error, ConfigurationError::Argument { .. }), "{error}");
    }
    let error = Bench::configure("9336", &[&blocks.address, "10"]).err().unwrap();
    assert!(matches!(error, ConfigurationError::Conflict(..)), "{error}");
    // The server does not have this device now, but it can get the device later.
    for address in [format!("{}:0191", tracks.address), "127.0.0.1:1:0190".to_owned()] {
        let error = Bench::configure("3390", &[&address]).err().unwrap();
        assert!(matches!(error, ConfigurationError::Unreachable { .. }), "{error}");
    }
}
