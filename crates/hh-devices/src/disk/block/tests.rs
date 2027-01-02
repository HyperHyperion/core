// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks with blocks.

use std::fs;
use std::path::PathBuf;

use super::super::create::{Format, NewBlockDisk, NewDisk};
use super::super::model::DiskType;
use super::super::tests::TestDirectory;
use super::super::{Compression, open};
use super::*;

/// The number of blocks of a disk for a test. The last group is not complete in each format.
const BLOCKS: u32 = 40_001;

/// Makes a disk, and returns the name of the file.
///
/// - `directory`: the directory for the file.
/// - `compression`: the compression method.
/// - `is_large`: the file has 64-bit positions.
fn new_disk(
    directory: &TestDirectory,
    compression: Option<Compression>,
    is_large: bool,
) -> PathBuf {
    let path = directory.0.join("disk.fba");
    let model = BlockModel::named("3370-a1").unwrap();
    let format = Format { is_large, compression };
    NewBlockDisk { blocks: BLOCKS, format, ..NewBlockDisk::new(model, "test01") }
        .create(&path)
        .unwrap();
    path
}

/// Opens a disk that the program can change.
///
/// - `path`: the name of the file.
fn open_disk(path: &Path) -> BlockDisk {
    BlockDisk::open(path, None, Access::ReadWrite, Part::default()).unwrap()
}

#[test]
fn a_model_has_the_smallest_sufficient_size() {
    let name = |device_type, blocks| {
        BlockModel::with_blocks(device_type, blocks).map(|model| model.names[0])
    };
    assert_eq!(name(0x3370, 1), Some("3370"));
    assert_eq!(name(0x3370, 558_001), Some("3370-2"));
    assert_eq!(name(0x3370, 9_999_999), Some("3370-2"));
    assert_eq!(name(0x9336, 9_999_999), Some("9336-20"));
    assert_eq!(name(0x3390, 1), None);
}

#[test]
fn a_disk_keeps_its_blocks() {
    let formats = [
        (None, false),
        (Some(Compression::None), false),
        (Some(Compression::Zlib), true),
        (Some(Compression::Bzip2), false),
    ];
    for (number, (compression, is_large)) in formats.into_iter().enumerate() {
        let directory = TestDirectory::new(&format!("blocks-{number}"));
        let path = new_disk(&directory, compression, is_large);
        let mut expected = vec![0_u8; BLOCKS as usize * BLOCK_LENGTH];
        let mut disk = open_disk(&path);
        assert_eq!((disk.blocks(), disk.file_count()), (BLOCKS, 1));
        let label = disk.read(1, 1).unwrap();
        assert_eq!(label[..10], [0xE5, 0xD6, 0xD3, 0xF1, 0xE3, 0xC5, 0xE2, 0xE3, 0xF0, 0xF1]);
        expected[BLOCK_LENGTH..2 * BLOCK_LENGTH].copy_from_slice(label);
        for round in 1..=200_u32 {
            // These factors give many positions, and also the last block.
            let first = BLOCKS - 1 - round.wrapping_mul(7919) % 35_003 * (round % 9).min(1);
            let data = disk.change(first, round).unwrap();
            data.fill(round as u8);
            let start = first as usize * BLOCK_LENGTH;
            expected[start..start + data.len()].fill(round as u8);
        }
        drop(disk);
        let mut disk = open_disk(&path);
        let mut first = 0;
        while first < BLOCKS {
            let data = disk.read(first, 77).unwrap();
            let start = first as usize * BLOCK_LENGTH;
            assert!(data == &expected[start..start + data.len()], "block {first}");
            first += (data.len() / BLOCK_LENGTH) as u32;
        }
        assert!(matches!(disk.read(BLOCKS, 1), Err(DiskError::NoTrack)));
    }
}

#[test]
fn a_disk_can_be_a_part_of_a_file() {
    let directory = TestDirectory::new("part");
    let path = new_disk(&directory, None, false);
    let open =
        |start, blocks| BlockDisk::open(&path, None, Access::ReadWrite, Part { start, blocks });
    let mut part = open(100, Some(50)).unwrap();
    assert_eq!(part.blocks(), 50);
    part.change(49, 9).unwrap().fill(7);
    assert!(part.read(50, 1).is_err());
    drop(part);
    let mut part = open(149, None).unwrap();
    assert_eq!(part.blocks(), BLOCKS - 149);
    assert_eq!(part.read(0, 2).unwrap(), [[7; BLOCK_LENGTH], [0; BLOCK_LENGTH]].concat());
    assert!(open(BLOCKS, None).is_err());
    assert!(open(1, Some(BLOCKS)).is_err());
}

#[test]
fn the_changes_of_a_compressed_disk_go_to_a_shadow_file() {
    let directory = TestDirectory::new("block-shadow");
    let path = new_disk(&directory, Some(Compression::Zlib), false);
    let first = fs::read(&path).unwrap();
    let shadow = directory.0.join("disk_1.sha");
    let part = Part::default();
    for _ in 0..2 {
        let mut disk = BlockDisk::open(&path, Some(&shadow), Access::ReadOnly, part).unwrap();
        assert_eq!((disk.file_count(), disk.access()), (2, Access::ReadWrite));
        disk.change(300, 1).unwrap().fill(1);
    }
    assert!(fs::read(&path).unwrap() == first);
    let mut disk = BlockDisk::open(&path, Some(&shadow), Access::ReadOnly, part).unwrap();
    assert_eq!(disk.read(300, 1).unwrap(), [1; BLOCK_LENGTH]);
    assert!(BlockDisk::open(&shadow, None, Access::ReadOnly, part).is_err());
}

#[test]
fn a_disk_with_tracks_is_different() {
    let directory = TestDirectory::new("different");
    let blocks = new_disk(&directory, Some(Compression::None), false);
    let error = open(&blocks, None, Access::ReadOnly).err().unwrap();
    assert!(error.to_string().contains("blocks"), "{error}");
    let tracks = directory.0.join("disk.ckd");
    let disk_type = DiskType::named("2311").unwrap();
    NewDisk { cylinders: 2, ..NewDisk::new(disk_type, "test01") }.create(&tracks).unwrap();
    let error = BlockDisk::open(&tracks, None, Access::ReadOnly, Part::default()).err().unwrap();
    assert!(error.to_string().contains("tracks"), "{error}");
}
