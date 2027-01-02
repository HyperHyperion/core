// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks.

use std::fs;
use std::path::PathBuf;

use super::create::NewDisk;
use super::model::DiskType;
use super::*;

/// A directory for one test. The value removes the directory when the test ends.
pub(super) struct TestDirectory(pub(super) PathBuf);

impl TestDirectory {
    /// Makes a directory.
    ///
    /// - `name`: a name that no other test uses.
    pub(super) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-disk-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Makes a disk that has the type 2311 and two cylinders. It returns the name of the file.
    pub(super) fn disk(&self) -> PathBuf {
        let path = self.0.join("disk.ckd");
        let disk_type = DiskType::named("2311").unwrap();
        NewDisk { cylinders: 2, ..NewDisk::new(disk_type, "test01") }.create(&path).unwrap();
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Opens a disk.
///
/// - `path`: the name of the file.
/// - `access`: what the program can do.
fn open_disk(path: &Path, access: Access) -> Disk {
    Disk::new(open(path, None, access).unwrap(), access)
}

#[test]
fn a_type_has_models() {
    let name = |device_type, cylinders| {
        DiskType::with_cylinders(device_type, cylinders).map(DiskType::name)
    };
    assert_eq!(name(0x3390, 1113), Some("3390-1"));
    assert_eq!(name(0x3390, 1115), Some("3390-2"));
    assert_eq!(name(0x3350, 560), Some("3350-1"));
    assert_eq!(name(0x3350, 9999), Some("3350-x"));
    assert_eq!(name(0x2305, 96), Some("2305-2"));
    assert_eq!(name(0x3505, 1), None);
    assert_eq!(DiskType::named("3380-k").unwrap().model.cylinders, 2655);
    assert!(DiskType::named("3380-Z").is_none());
}

#[test]
fn a_new_disk_has_a_label() {
    let directory = TestDirectory::new("label");
    let mut disk = open_disk(&directory.disk(), Access::ReadWrite);
    assert_eq!(disk.geometry(), Geometry { cylinders: 2, heads: 10, track_size: 4096 });
    assert!(disk.store().serial().iter().all(u8::is_ascii_digit));
    disk.select(0, 0).unwrap();
    let label = &disk.track()[225..][..16];
    // "VOL1TEST01" in the character set of the guest, and the address of the contents.
    let expected =
        [0xE5, 0xD6, 0xD3, 0xF1, 0xE3, 0xC5, 0xE2, 0xE3, 0xF0, 0xF1, 0xC0, 0, 0, 0, 1, 1];
    assert_eq!(label, expected);
    disk.select(1, 9).unwrap();
    assert_eq!(disk.track()[..21], [0, 0, 1, 0, 9, 0, 1, 0, 9, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(matches!(disk.select(2, 0), Err(DiskError::NoTrack)));
    assert!(matches!(disk.select(0, 10), Err(DiskError::NoTrack)));
}

#[test]
fn the_host_gets_the_changes() {
    let directory = TestDirectory::new("change");
    let path = directory.disk();
    let mut disk = open_disk(&path, Access::ReadWrite);
    disk.select(1, 2).unwrap();
    disk.change(100..104).unwrap().copy_from_slice(b"abcd");
    disk.change(50..51).unwrap()[0] = b'x';
    // Another track writes the changes of the first one.
    disk.select(1, 3).unwrap();
    let mut second = open_disk(&path, Access::ReadWrite);
    second.select(1, 2).unwrap();
    assert_eq!((second.track()[50], &second.track()[100..104]), (b'x', &b"abcd"[..]));
    assert!(matches!(disk.change(4096..4097), Err(DiskError::InvalidTrack)));
}

#[test]
fn the_cache_keeps_the_changes() {
    let directory = TestDirectory::new("cache");
    let path = directory.0.join("large");
    let disk_type = DiskType::named("3330").unwrap();
    NewDisk { cylinders: 3, ..NewDisk::new(disk_type, "") }.create(&path).unwrap();
    let mut disk = open_disk(&path, Access::ReadWrite);
    // The number of tracks is larger than the cache.
    let tracks = (0..3).flat_map(|cylinder| (0..19).map(move |head| (cylinder, head)));
    for round in 1..=3 {
        for (cylinder, head) in tracks.clone() {
            disk.select(cylinder, head).unwrap();
            assert_eq!(disk.track()[500], if round == 1 { 0 } else { round - 1 + head as u8 });
            disk.change(500..501).unwrap()[0] = round + head as u8;
        }
    }
}

#[test]
fn the_operator_can_protect_a_disk() {
    let directory = TestDirectory::new("protect");
    let path = directory.disk();
    let before = fs::read(&path).unwrap();
    let mut disk = open_disk(&path, Access::ReadOnly);
    disk.select(0, 1).unwrap();
    assert!(matches!(disk.change(30..40), Err(DiskError::ReadOnly)));
    let mut disk = open_disk(&path, Access::PretendsToWrite);
    disk.select(0, 1).unwrap();
    disk.change(30..40).unwrap().fill(7);
    assert_eq!(disk.track()[30], 0);
    drop(disk);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_damaged_track_is_an_error() {
    let directory = TestDirectory::new("damage");
    let path = directory.disk();
    let mut bytes = fs::read(&path).unwrap();
    bytes[512 + 4096 + 4] = 9;
    fs::write(&path, bytes).unwrap();
    let mut disk = open_disk(&path, Access::ReadWrite);
    disk.select(0, 0).unwrap();
    for _ in 0..2 {
        assert!(matches!(disk.select(0, 1), Err(DiskError::InvalidTrack)));
    }
    disk.select(0, 2).unwrap();
}

#[test]
fn a_disk_can_have_more_than_one_file() {
    let directory = TestDirectory::new("segments");
    let path = directory.disk();
    let bytes = fs::read(&path).unwrap();
    let (header, data) = bytes.split_at(512);
    // The first file gets both cylinders. The second file gets two cylinders with new numbers.
    let mut other = data.to_vec();
    for track in other.chunks_mut(4096) {
        track[2] += 2;
    }
    for (name, sequence, last, data) in [("big_1.ckd", 1, 1, data), ("big_2.ckd", 2, 0, &other)] {
        let mut header = header.to_vec();
        header[17..19].copy_from_slice(&[sequence, last]);
        fs::write(directory.0.join(name), [&header, data].concat()).unwrap();
    }
    let mut disk = open_disk(&directory.0.join("big_1.ckd"), Access::ReadWrite);
    assert_eq!((disk.geometry().cylinders, disk.store().file_count()), (4, 2));
    for cylinder in [0, 3, 1, 2] {
        disk.select(cylinder, 5).unwrap();
        assert_eq!(disk.track()[2], cylinder as u8);
    }
    assert!(open(&directory.0.join("big_2.ckd"), None, Access::ReadOnly).is_err());
    fs::remove_file(directory.0.join("big_2.ckd")).unwrap();
    let error = open(&directory.0.join("big_1.ckd"), None, Access::ReadOnly).err().unwrap();
    assert!(error.to_string().contains("big_2.ckd"));
}

#[test]
fn a_file_that_is_not_a_disk_is_an_error() {
    let directory = TestDirectory::new("error");
    let path = directory.disk();
    let bytes = fs::read(&path).unwrap();
    let reason = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = bytes.clone();
        change(&mut bytes);
        fs::write(&path, bytes).unwrap();
        open(&path, None, Access::ReadOnly).err().unwrap().to_string()
    };
    assert!(reason(&|bytes| bytes.truncate(100)).contains("too short"));
    assert!(reason(&|bytes| bytes.truncate(5000)).contains("size"));
    assert!(reason(&|bytes| bytes[0] = b'X').contains("not an image"));
    assert!(reason(&|bytes| bytes[4] = b'S').contains("changes"));
    assert!(reason(&|bytes| bytes[8] = 0).contains("header"));
    assert!(reason(&|bytes| bytes[17] = 2).contains("sequence"));
    assert!(reason(&|bytes| bytes[18] = 9).contains("last cylinder"));
    assert!(open(&directory.0.join("none"), None, Access::ReadOnly).is_err());
}

#[test]
fn a_new_disk_does_not_replace_a_file() {
    let directory = TestDirectory::new("exists");
    let path = directory.disk();
    let disk_type = DiskType::named("2311").unwrap();
    assert!(NewDisk::new(disk_type, "A").create(&path).is_err());
    let other = directory.0.join("other");
    assert!(NewDisk::new(disk_type, "TOOLONG").create(&other).is_err());
    assert!(NewDisk { cylinders: 0, ..NewDisk::new(disk_type, "A") }.create(&other).is_err());
}
