// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks.

use std::path::PathBuf;

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::ConfigurationError;
use hh_devices::disk::Compression;
use hh_devices::disk::create::{Format, NewDisk};
use hh_devices::disk::model::DiskType;

use crate::support::{Bench, End, GOOD, Step, control, ends, guest, jump, read, write};

/// The status of a command that reads a record without data.
const END_OF_FILE: UnitStatus = UnitStatus(UnitStatus::COMPLETE.0 | UnitStatus::UNIT_EXCEPTION.0);

/// A small disk image for one test. The value removes the file when the test ends.
struct TestDisk {
    device_type: u16,
    path: PathBuf,
}

impl TestDisk {
    /// Makes a disk with two cylinders and the label `TEST01`.
    ///
    /// - `name`: a name that no other test uses.
    /// - `device_type`: the number of the type.
    fn new(name: &str, device_type: u16) -> Self {
        let name = format!("hh-controllers-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let disk_type = DiskType::with_cylinders(device_type, 2).unwrap();
        let disk = NewDisk { cylinders: 2, ..NewDisk::new(disk_type, "TEST01") };
        disk.create(&path).unwrap();
        Self { device_type, path }
    }

    /// Makes a machine with the disk.
    ///
    /// - `options`: the arguments after the file.
    fn bench(&self, options: &[&str]) -> Bench {
        let arguments = [&[self.path.to_str().unwrap()], options].concat();
        Bench::new(&format!("{:04X}", self.device_type), &arguments)
    }
}

impl Drop for TestDisk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Makes a seek command.
///
/// - `cylinder`: the cylinder.
/// - `head`: the head.
fn seek(cylinder: u8, head: u8) -> Step {
    write(0x07, &[0, 0, 0, cylinder, 0, head])
}

/// Makes a channel program that finds a record, and then does other commands.
///
/// - `track`: the cylinder and the head.
/// - `record`: the number of the record.
/// - `rest`: the other commands. The first one has position 3.
fn find((cylinder, head): (u8, u8), record: u8, rest: Vec<Step>) -> Vec<Step> {
    let mut steps =
        vec![seek(cylinder, head), write(0x31, &[0, cylinder, 0, head, record]), jump(1)];
    steps.extend(rest);
    steps
}

/// Makes the count field, the key and the data of a record.
///
/// - `track`: the cylinder and the head.
/// - `record`: the number of the record.
/// - `key`: the key.
/// - `data`: the data.
fn record((cylinder, head): (u8, u8), record: u8, key: &[u8], data: &[u8]) -> Vec<u8> {
    let [d0, d1] = (data.len() as u16).to_be_bytes();
    let count = [0, cylinder, 0, head, record, key.len() as u8, d0, d1];
    [&count[..], key, data].concat()
}

/// Makes a command that defines an extent in cylinder 0.
///
/// - `mask`: the file mask.
/// - `length`: the size of the blocks.
/// - `last_head`: the last head of the extent.
fn extent(mask: u8, length: u16, last_head: u8) -> Step {
    let [l0, l1] = length.to_be_bytes();
    write(0x63, &[mask, 0xC0, l0, l1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, last_head])
}

/// Makes a command that locates a record of cylinder 0, head 1.
///
/// - `operation`: the operation byte.
/// - `count`: the number of commands in the domain.
/// - `record`: the number of the record.
fn locate(operation: u8, count: u8, record: u8) -> Step {
    let target = [operation, 0, 0, count, 0, 0, 0, 1, 0, 0, 0, 1, record, 0, 0, 0];
    write(0x47, &target)
}

/// Writes three records with keys on cylinder 0, head 1. The data have four bytes.
///
/// - `bench`: the machine.
fn write_records(bench: &Bench) {
    let track = (0, 1);
    let steps = vec![
        write(0x1D, &record(track, 1, b"AA", b"1111")),
        write(0x1D, &record(track, 2, b"BB", b"2222")),
        write(0x1D, &record(track, 3, b"CC", b"3333")),
    ];
    assert_eq!(bench.run(&find(track, 0, steps)), GOOD);
}

#[test]
fn the_first_record_starts_a_system() {
    let disk = TestDisk::new("ipl", 0x3390);
    let bench = disk.bench(&[]);
    assert_eq!(bench.run(&[read(0x02, 24), read(0x06, 144)]), GOOD);
    assert_eq!(bench.data(0, 10), [0, 0x0A, 0, 0, 0, 0, 0, 0x0F, 3, 0]);
}

#[test]
fn a_program_finds_a_record() {
    for device_type in [0x2311, 0x2314, 0x3330, 0x3350, 0x3380, 0x3390] {
        let disk = TestDisk::new(&format!("find-{device_type:04X}"), device_type);
        let bench = disk.bench(&[]);
        assert_eq!(bench.run(&find((0, 0), 3, vec![read(0x06, 80)])), GOOD);
        assert_eq!(bench.data(3, 10), guest("VOL1TEST01"));
        // The search passes the index of the track two times, and then it stops.
        let missing = bench.run(&find((0, 0), 99, vec![read(0x06, 80)]));
        assert_eq!(missing.unit, UnitStatus::FAILED);
        assert_eq!(bench.sense(2), [0, 0x08]);
    }
}

#[test]
fn a_program_writes_and_reads_records() {
    let disk = TestDisk::new("write", 0x3380);
    write_records(&disk.bench(&[]));
    // The new machine reads the file again.
    let bench = disk.bench(&[]);
    let steps = find((0, 1), 1, vec![read(0x0E, 6), read(0x1E, 14), read(0x92, 8)]);
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.data(3, 6), b"AA1111");
    assert_eq!(bench.data(4, 14), record((0, 1), 2, b"BB", b"2222"));
    assert_eq!(bench.data(5, 8), [0, 0, 0, 1, 3, 2, 0, 4]);

    // A search for a key, and an update that is shorter than the record.
    let steps = [seek(0, 1), write(0x29, b"BB"), jump(1), write(0x05, b"xy"), read(0x1E, 14)];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.data(4, 14), record((0, 1), 3, b"CC", b"3333"));
    let steps = [seek(0, 1), read(0x5E, 100).quiet()];
    assert_eq!(bench.run(&steps), End { residual: 100 - 3 * 14, ..GOOD });
    assert_eq!(bench.data(1, 28)[14..], record((0, 1), 2, b"BB", b"xy\0\0"));

    // An erase removes the records after the one that the program found.
    let erase = vec![write(0x11, &[0; 8]), control(0x03)];
    assert_eq!(bench.run(&find((0, 1), 1, erase)), End { residual: 1, ..GOOD });
    let end = bench.run(&[seek(0, 1), read(0x5E, 100).quiet()]);
    assert_eq!(end, End { residual: 100 - 14, ..GOOD });
}

#[test]
fn a_record_without_data_is_the_end_of_a_file() {
    let disk = TestDisk::new("end", 0x3390);
    let bench = disk.bench(&[]);
    assert_eq!(bench.run(&find((1, 2), 0, vec![write(0x1D, &record((1, 2), 1, b"", b""))])), GOOD);
    let end = bench.run(&[seek(1, 2), read(0x06, 80).quiet()]);
    assert_eq!(end, End { residual: 80, ..ends(END_OF_FILE) });
}

#[test]
fn a_write_needs_a_search() {
    let disk = TestDisk::new("sequence", 0x3390);
    let bench = disk.bench(&[]);
    let sequence_error = |steps: &[Step]| {
        assert_eq!(bench.run(steps).unit, UnitStatus::FAILED);
        let sense = bench.sense(32);
        assert_eq!((sense[0], sense[7]), (0x80, 0x02));
    };
    sequence_error(&[seek(0, 0), write(0x05, &[0; 80])]);
    sequence_error(&[seek(0, 0), write(0x1D, &[0; 8])]);
    // The control command removes the result of the search.
    sequence_error(&find((0, 0), 3, vec![control(0x03), write(0x05, &[0; 80])]));
}

#[test]
fn some_control_units_need_a_seek() {
    let disk = TestDisk::new("seek", 0x3390);
    let bench = disk.bench(&["cu=3990-6"]);
    assert_eq!(bench.run(&[read(0x06, 10)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(8), [0x80, 0, 0, 0, 0, 0, 0, 0x22]);
    let disk = TestDisk::new("no-seek", 0x3330);
    assert_eq!(disk.bench(&[]).run(&[read(0x06, 24)]), GOOD);
}

#[test]
fn a_command_can_continue_on_the_next_track() {
    let disk = TestDisk::new("multitrack", 0x3380);
    let bench = disk.bench(&[]);
    // Record 1 of cylinder 0 is only on the first track. The search for a key examines all
    // tracks of the cylinder.
    write_records(&bench);
    let steps = [seek(0, 0), write(0xA9, b"CC"), jump(1), read(0x06, 4)];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.data(3, 4), b"3333");
    let steps = [seek(0, 0), write(0xA9, b"DD"), jump(1)];
    assert_eq!(bench.run(&steps).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0, 0x20]);
    // The file mask does not permit the next track.
    let steps = [seek(0, 0), write(0x1F, &[0x18]), write(0xA9, b"CC"), jump(2)];
    assert_eq!(bench.run(&steps).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0, 0x04]);
}

#[test]
fn an_old_control_unit_sets_the_sector_with_a_seek() {
    let disk = TestDisk::new("sector", 0x3350);
    let bench = disk.bench(&[]);
    // The first byte is the sector. For the usual seek command, it must be zero.
    assert_eq!(bench.run(&[write(0x27, &[24, 0, 0, 1, 0, 2])]), GOOD);
    assert_eq!(bench.run(&[write(0x07, &[24, 0, 0, 1, 0, 2])]).unit, UnitStatus::FAILED);
    let sense = bench.sense(8);
    assert_eq!((sense[0], &sense[5..]), (0x80, &[1, 2, 0x04][..]));
}

#[test]
fn a_domain_updates_records() {
    let disk = TestDisk::new("domain", 0x3390);
    let bench = disk.bench(&[]);
    write_records(&bench);
    let steps =
        [extent(0x80, 4, 1), locate(0x01, 2, 2), write(0x85, b"new2"), write(0x85, b"new3")];
    assert_eq!(bench.run(&steps), GOOD);
    let steps =
        [extent(0x40, 1000, 1), locate(0x06, 3, 1), read(0x86, 4), read(0x8E, 6), read(0x86, 4)];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!([bench.data(2, 4), bench.data(3, 6), bench.data(4, 4)].concat(), b"1111BBnew2new3");

    // The program must do all commands of the domain.
    let steps = [extent(0x40, 1000, 1), locate(0x06, 2, 1), read(0x06, 4)];
    assert_eq!(bench.run(&steps).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x81, 0]);
    // The length of the record is not that of the extent.
    let steps = [extent(0x80, 8, 1), locate(0x01, 1, 2), write(0x85, b"12345678")];
    assert_eq!(bench.run(&steps).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0, 0x40]);
    // The record does not exist.
    assert_eq!(bench.run(&[extent(0x40, 4, 1), locate(0x06, 1, 9)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0, 0x08]);
    // The track is not in the extent.
    let steps = [extent(0x40, 4, 1), seek(0, 2)];
    assert_eq!(bench.run(&steps).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0, 0x04]);
}

#[test]
fn a_domain_formats_and_reads_tracks() {
    let disk = TestDisk::new("format", 0x3390);
    let bench = disk.bench(&[]);
    let steps = [
        extent(0xC0, 100, 2),
        locate(0x03, 3, 0),
        write(0x1D, &record((0, 1), 1, b"", b"first")),
        write(0x1D, &record((0, 1), 2, b"", b"second")),
        write(0x9D, &record((0, 2), 1, b"", b"third")),
    ];
    assert_eq!(bench.run(&steps), GOOD);
    let steps = [extent(0x40, 100, 2), locate(0x4C, 2, 0), read(0xDE, 51), read(0xDE, 37)];
    assert_eq!(bench.run(&steps), GOOD);
    let track = bench.data(2, 51);
    assert_eq!(track[..16], record((0, 1), 0, b"", &[0; 8]));
    assert_eq!(track[16..29], record((0, 1), 1, b"", b"first"));
    assert_eq!(track[43..], [0xFF; 8]);
    assert_eq!(bench.data(3, 29)[16..], record((0, 2), 1, b"", b"third"));
}

#[test]
fn one_command_can_do_the_functions_of_many() {
    let disk = TestDisk::new("prefix", 0x3390);
    let bench = disk.bench(&[]);
    write_records(&bench);
    let mut prefix = [0; 64];
    prefix[..2].copy_from_slice(&[1, 0x80]);
    prefix[12..28].copy_from_slice(&[0x40, 0xC0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1]);
    prefix[44..57].copy_from_slice(&[0x06, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 3]);
    assert_eq!(bench.run(&[write(0xE7, &prefix), read(0x86, 4)]), GOOD);
    assert_eq!(bench.data(1, 4), b"3333");
}

#[test]
fn a_record_can_use_two_tracks() {
    let disk = TestDisk::new("overflow", 0x3330);
    let bench = disk.bench(&[]);
    assert_eq!(
        bench.run(&find((0, 1), 0, vec![write(0x01, &record((0, 1), 1, b"", b"part 1"))])),
        GOOD
    );
    assert_eq!(
        bench.run(&find((0, 2), 0, vec![write(0x1D, &record((0, 2), 1, b"", b"part 2"))])),
        GOOD
    );
    assert_eq!(bench.run(&find((0, 1), 1, vec![read(0x06, 12)])), GOOD);
    assert_eq!(bench.data(3, 12), b"part 1part 2");
    assert_eq!(bench.run(&find((0, 1), 1, vec![write(0x05, b"PART 3PART 4")])), GOOD);
    assert_eq!(bench.run(&[seek(0, 2), read(0x06, 6)]), GOOD);
    assert_eq!(bench.data(1, 6), b"PART 4");
    assert_eq!(bench.run(&[seek(0, 1), read(0x12, 8)]), GOOD);
    assert_eq!(bench.data(1, 8), [0, 0, 0, 1, 1, 0, 0, 6]);
}

#[test]
fn the_operator_protects_a_disk() {
    let disk = TestDisk::new("protect", 0x3390);
    let change = || find((0, 0), 3, vec![write(0x05, &[0x40; 80])]);
    let bench = disk.bench(&["ro"]);
    assert_eq!(bench.run(&change()).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(8), [0x10, 0x02, 0, 0, 0, 0, 0, 0x10]);
    assert_eq!(bench.run(&[extent(0, 80, 1), locate(0x01, 1, 1)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(8), [0x10, 0x02, 0, 0, 0, 0, 0, 0x04]);

    let bench = disk.bench(&["readonly", "fakewrite"]);
    assert_eq!(bench.run(&change()), GOOD);
    assert_eq!(bench.run(&find((0, 0), 3, vec![read(0x06, 80)])), GOOD);
    assert_eq!(bench.data(3, 4), guest("VOL1"));
    assert!(bench.panel.describe().ends_with(" ro fw [cu 2107] [2 cyls]"));
}

#[test]
fn the_changes_of_a_compressed_disk_can_go_to_a_shadow_file() {
    let directory = std::env::temp_dir().join(format!("hh-shadow-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("disk.cckd");
    let disk_type = DiskType::with_cylinders(0x3390, 2).unwrap();
    let format = Format { compression: Some(Compression::Zlib), ..Format::default() };
    let disk = NewDisk { cylinders: 2, format, ..NewDisk::new(disk_type, "TEST01") };
    disk.create(&path).unwrap();
    let image = std::fs::read(&path).unwrap();

    let shadow = format!("sf=\"{}\"", directory.join("disk_1.sha").display());
    let arguments = [path.to_str().unwrap(), "ro", &shadow];
    let bench = Bench::new("3390", &arguments);
    write_records(&bench);
    assert!(bench.panel.describe().ends_with("cckd [cu 2107] [2 cyls] [2 files]"));
    drop(bench);
    assert!(std::fs::read(&path).unwrap() == image);

    let bench = Bench::new("3390", &arguments);
    assert_eq!(bench.run(&find((0, 1), 2, vec![read(0x06, 4)])), GOOD);
    assert_eq!(bench.data(3, 4), *b"2222");
    drop(bench);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn the_control_unit_describes_the_disk() {
    let disk = TestDisk::new("describe", 0x3390);
    let bench = disk.bench(&["cu=3990-3", "ser=123456789012"]);
    assert_eq!(bench.run(&[read(0xE4, 20)]), GOOD);
    assert_eq!(bench.data(0, 12), [0xFF, 0x39, 0x90, 0xEC, 0x33, 0x90, 2, 0, 0x40, 0xFA, 1, 0]);
    assert_eq!(bench.run(&[read(0x64, 64), read(0xFA, 256)]), GOOD);
    let characteristics = bench.data(0, 64);
    assert_eq!(characteristics[..6], [0x39, 0x90, 0xEC, 0x33, 0x90, 2]);
    assert_eq!(characteristics[12..20], [0, 2, 0, 15, 224, 0, 0xE5, 0xA2]);
    assert_eq!(bench.data(1, 30)[4..], guest("003390002HRCZZ123456789012"));
}

#[test]
fn a_program_controls_the_subsystem() {
    let disk = TestDisk::new("subsystem", 0x3390);
    let bench = disk.bench(&[]);
    let statistics = [0x18, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    assert_eq!(bench.run(&[write(0x27, &statistics), read(0x3E, 96)]), GOOD);
    assert_eq!(bench.data(1, 2), [0, 0x0C]);
    let end = bench.run(&[write(0x27, &statistics), read(0x12, 8)]);
    assert_eq!(end.unit, UnitStatus::FAILED);

    // A group of paths stays until the program removes it.
    let group = [&[0][..], b"PATH  GROUP"].concat();
    assert_eq!(bench.run(&[write(0xAF, &group)]), GOOD);
    assert_eq!(bench.run(&[read(0xB4, 32)]), GOOD);
    assert_eq!(bench.run(&[read(0x34, 12)]), GOOD);
    assert_eq!(bench.data(0, 12), [&[0x30][..], b"PATH  GROUP"].concat());
    assert_eq!(bench.run(&[read(0x94, 32)]), GOOD);
    assert_eq!(bench.run(&[read(0x34, 12)]), GOOD);
    assert_eq!(bench.data(0, 1), [0]);
}

#[test]
fn a_short_read_reports_the_length() {
    let disk = TestDisk::new("length", 0x3390);
    let bench = disk.bench(&[]);
    let end = bench.run(&find((0, 0), 3, vec![read(0x06, 40)]));
    assert_eq!(end, End { channel: ChannelStatus::INCORRECT_LENGTH, ..GOOD });
    let steps = find((0, 0), 3, vec![read(0x06, 4).chain_data(), read(0x06, 76)]);
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.data(4, 6), guest("TEST01"));
}

#[test]
fn the_configuration_can_be_wrong() {
    let disk = TestDisk::new("wrong", 0x3390);
    let path = disk.path.to_str().unwrap();
    for (name, arguments) in [
        ("3390", &[path, "fw"][..]),
        ("3390", &[path, "cu=1234"]),
        ("3390", &[path, "ser=12"]),
        ("3390", &[path, "other"]),
        ("3330", &[path]),
    ] {
        let error = Bench::configure(name, arguments).err().unwrap();
        assert!(matches!(error, ConfigurationError::Argument { .. }), "{error}");
    }
    let error = Bench::configure("3390", &["/does/not/exist"]).err().unwrap();
    assert!(matches!(error, ConfigurationError::Host { .. }));
    assert!(matches!(Bench::configure("3390", &[]).err(), Some(ConfigurationError::Missing(_))));
}
