// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks that have blocks.

use std::path::PathBuf;

use hh_channel::{ChannelStatus, UnitStatus};
use hh_devices::disk::Compression;
use hh_devices::disk::block::BlockModel;
use hh_devices::disk::create::{Format, NewBlockDisk};

use crate::support::{Bench, GOOD, Step, control, guest, read, write};

/// The number of bytes in a block.
const BLOCK: usize = 512;
/// The operations of a locate command.
const WRITE: u8 = 1;
const READ: u8 = 6;

/// A small disk image for one test. The value removes the file when the test ends.
struct TestDisk(PathBuf);

impl TestDisk {
    /// Makes a disk with 1000 blocks and the label `TEST01`.
    ///
    /// - `name`: a name that no other test uses.
    /// - `compression`: the compression method.
    fn new(name: &str, compression: Option<Compression>) -> Self {
        let name = format!("hh-controllers-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let model = BlockModel::named("9336").unwrap();
        let format = Format { compression, ..Format::default() };
        NewBlockDisk { blocks: 1000, format, ..NewBlockDisk::new(model, "TEST01") }
            .create(&path)
            .unwrap();
        Self(path)
    }

    /// Makes a machine with the disk.
    ///
    /// - `options`: the arguments after the file.
    fn bench(&self, options: &[&str]) -> Bench {
        Bench::new("9336", &[&[self.0.to_str().unwrap()], options].concat())
    }
}

impl Drop for TestDisk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Makes a command that selects the blocks that the program can use. The program calls the first
/// one 50.
///
/// - `mask`: the mask that controls the write operations.
/// - `start`: the position on the disk.
/// - `count`: the number of blocks.
fn extent(mask: u8, start: u16, count: u16) -> Step {
    let [s0, s1] = start.to_be_bytes();
    let [l0, l1] = (50 + count - 1).to_be_bytes();
    write(0x63, &[mask, 0, 0, 0, 0, 0, s0, s1, 0, 0, 0, 50, 0, 0, l0, l1])
}

/// Makes a command that selects the blocks for the next command.
///
/// - `operation`: the operation.
/// - `first`: the first block.
/// - `count`: the number of blocks.
fn locate(operation: u8, first: u16, count: u8) -> Step {
    let [f0, f1] = first.to_be_bytes();
    write(0x43, &[operation, 0, 0, count, 0, 0, f0, f1])
}

/// Examines that the disk rejects a channel program.
///
/// - `bench`: the machine.
/// - `steps`: the commands.
fn assert_rejected(bench: &Bench, steps: &[Step]) {
    assert!(bench.run(steps).unit.contains(UnitStatus::UNIT_CHECK));
    assert_eq!(bench.sense(24)[..2], [0x80, 0]);
}

#[test]
fn a_program_reads_the_blocks_that_it_wrote() {
    for (number, compression) in [None, Some(Compression::Zlib)].into_iter().enumerate() {
        let disk = TestDisk::new(&format!("blocks-{number}"), compression);
        let data: Vec<u8> = (0..3 * BLOCK).map(|byte| (byte / 7) as u8).collect();
        let bench = disk.bench(&[]);
        // The blocks are in two groups of an image that is not compressed, and also in two
        // groups of a compressed image.
        let steps = [extent(0, 117, 9), locate(WRITE, 51, 3), write(0x41, &data)];
        assert_eq!(bench.run(&steps), GOOD);
        drop(bench);
        let bench = disk.bench(&[]);
        let steps = [control(3), extent(0, 118, 3), locate(READ, 50, 3), read(0x42, 1536)];
        assert_eq!(bench.run(&steps), GOOD);
        assert_eq!(bench.data(3, data.len()), data);
    }
}

#[test]
fn the_first_block_starts_a_system() {
    let disk = TestDisk::new("block-ipl", None);
    let bench = disk.bench(&[]);
    let steps = [read(0x02, 512), write(0x43, &[READ, 0, 0, 1, 0, 0, 0, 1]), read(0x42, 512)];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.data(2, 10), guest("VOL1TEST01"));
}

#[test]
fn zeros_follow_data_that_are_too_short() {
    let disk = TestDisk::new("short", None);
    let bench = disk.bench(&[]);
    let fill = [extent(0, 10, 2), locate(WRITE, 50, 2), write(0x41, &[7; 2 * BLOCK])];
    assert_eq!(bench.run(&fill), GOOD);
    let short = [extent(0, 10, 2), locate(WRITE, 50, 2), write(0x41, &[8; 4])];
    assert_eq!(bench.run(&short).channel, ChannelStatus::INCORRECT_LENGTH);
    let check = [extent(0, 10, 2), locate(READ, 50, 2), read(0x42, 1024)];
    assert_eq!(bench.run(&check), GOOD);
    let mut expected = vec![0; 2 * BLOCK];
    expected[..4].fill(8);
    assert_eq!(bench.data(2, 2 * BLOCK), expected);
}

#[test]
fn the_extent_limits_the_program() {
    let disk = TestDisk::new("limits", None);
    let bench = disk.bench(&[]);
    for steps in [
        // The extent, the locate command or its operation is not correct.
        vec![extent(0, 990, 11)],
        vec![extent(0x20, 0, 1)],
        vec![extent(0, 0, 1), extent(0, 0, 1)],
        vec![locate(READ, 50, 1)],
        vec![extent(0, 0, 9), locate(READ, 49, 1)],
        vec![extent(0, 0, 9), locate(READ, 50, 10)],
        vec![extent(0, 0, 9), locate(READ, 50, 0)],
        vec![extent(0, 0, 9), locate(3, 50, 1)],
        // The mask does not permit to write.
        vec![extent(0x40, 0, 9), locate(WRITE, 50, 1)],
        // The command does not agree with the one before it.
        vec![extent(0, 0, 9), locate(READ, 50, 1), write(0x41, &[0; BLOCK])],
        vec![extent(0, 0, 9), locate(WRITE, 50, 1), read(0x42, 512)],
        vec![extent(0, 0, 9), read(0x42, 512)],
        vec![extent(0, 0, 9), read(0xB4, 24)],
        vec![read(0x06, 1)],
    ] {
        assert_rejected(&bench, &steps);
    }
    assert_eq!(bench.run(&[extent(0, 990, 10), locate(READ, 59, 1), read(0x42, 512)]), GOOD);
}

#[test]
fn a_disk_has_an_identification() {
    let disk = TestDisk::new("block-identifier", None);
    // The last 900 blocks of the file are the disk.
    let bench = disk.bench(&["100", "*"]);
    assert_eq!(bench.run(&[read(0xE4, 7), read(0x64, 32), read(0xB4, 24)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x63, 0x10, 1, 0x93, 0x36, 0]);
    let characteristics = [0x30, 8, 0x21, 0x11, 2, 0, 0, 0, 0, 63, 0, 0, 1, 59, 0, 0, 3, 0x84];
    assert_eq!(bench.data(1, 18), characteristics);
    assert!(bench.panel.describe().contains("[start 100] [900 blocks]"));
}

#[test]
fn the_operator_protects_the_disk() {
    let disk = TestDisk::new("block-read-only", None);
    let steps = [extent(0, 10, 2), locate(WRITE, 50, 1), write(0x41, &[7; BLOCK])];
    let bench = disk.bench(&["ro"]);
    assert!(bench.run(&steps).unit.contains(UnitStatus::UNIT_CHECK));
    assert_eq!(bench.sense(24)[..2], [0x10, 2]);
    drop(bench);
    let bench = disk.bench(&["ro", "fw"]);
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.run(&[extent(0, 10, 2), locate(READ, 50, 1), read(0x42, 512)]), GOOD);
    assert_eq!(bench.data(2, BLOCK), [0; BLOCK]);
}

#[test]
fn incorrect_arguments_are_errors() {
    let disk = TestDisk::new("block-arguments", None);
    let file = disk.0.to_str().unwrap();
    for arguments in
        [&[][..], &["no-such-file"], &[file, "1000"], &[file, "0", "1001"], &[file, "1", "2", "3"]]
    {
        assert!(Bench::configure("3370", arguments).is_err(), "{arguments:?}");
    }
    assert!(Bench::configure("3390", &[file]).is_err());
}
