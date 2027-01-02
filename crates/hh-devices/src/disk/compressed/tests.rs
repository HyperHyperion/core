// SPDX-License-Identifier: QPL-1.0

//! Tests of the compressed disk images.

use std::collections::HashMap;
use std::fs;

use super::super::create::{Format, NewDisk};
use super::super::model::DiskType;
use super::super::open;
use super::super::tests::TestDirectory;
use super::*;

/// The number of heads of a disk for a test.
const HEADS: u32 = 15;

/// Makes a 3390 disk with 100 cylinders. It returns the name of the file.
///
/// - `directory`: the directory for the file.
/// - `compression`: the compression method.
/// - `is_large`: the file has 64-bit positions.
fn new_disk(directory: &TestDirectory, compression: Compression, is_large: bool) -> PathBuf {
    let path = directory.0.join("disk.cckd");
    let disk_type = DiskType::named("3390").unwrap();
    let format = Format { is_large, compression: Some(compression) };
    NewDisk { cylinders: 100, format, ..NewDisk::new(disk_type, "test01") }.create(&path).unwrap();
    path
}

/// Returns the next number of a sequence that looks random.
///
/// - `state`: the state of the sequence.
fn random(state: &mut u32) -> u32 {
    *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
    *state >> 16
}

/// Makes a track with random records, or an empty track.
///
/// - `track`: the number of the track.
/// - `state`: the state of the random sequence.
fn random_track(track: u32, state: &mut u32) -> Vec<u8> {
    let address = (track / HEADS, track % HEADS);
    let kind = random(state) % 8;
    if kind < 3 {
        return empty_track(kind as u8, address);
    }
    let mut builder = TrackBuilder::new(address.0 as u16, address.1 as u16);
    for _ in 0..random(state) % 10 {
        let mut data = vec![random(state) as u8; random(state) as usize % 4000];
        if kind == 3 {
            // These bytes do not become smaller.
            data.iter_mut().for_each(|byte| *byte = random(state) as u8);
        }
        builder.record(&[7; 8], &data);
    }
    builder.end()
}

/// Reads a track, and returns its image, to its end.
///
/// - `store`: the disk.
/// - `track`: the number of the track.
fn read(store: &mut dyn TrackStore, track: u32) -> io::Result<Vec<u8>> {
    let mut image = vec![0xEE; store.geometry().track_size];
    store.read(track, &mut image)?;
    image.truncate(used_length(&image));
    Ok(image)
}

/// Writes a track.
///
/// - `store`: the disk.
/// - `track`: the number of the track.
/// - `image`: the image, to its end.
fn write(store: &mut dyn TrackStore, track: u32, image: &[u8]) -> io::Result<()> {
    store.write(track, image, 0..image.len())
}

#[test]
fn a_disk_keeps_its_tracks() {
    for (method, name) in
        [(Compression::None, "none"), (Compression::Zlib, "zlib"), (Compression::Bzip2, "bzip2")]
    {
        for is_large in [false, true] {
            let directory = TestDirectory::new(&format!("tracks-{name}-{is_large}"));
            let path = new_disk(&directory, method, is_large);
            let mut expected = HashMap::new();
            let mut state = 1;
            for _ in 0..4 {
                let mut store = open(&path, None, Access::ReadWrite).unwrap();
                for _ in 0..300 {
                    let track = random(&mut state) % (100 * HEADS);
                    if random(&mut state).is_multiple_of(3) {
                        let found = read(&mut *store, track).unwrap();
                        if let Some(image) = expected.get(&track) {
                            assert!(found == *image, "track {track}");
                        }
                        continue;
                    }
                    let image = random_track(track, &mut state);
                    write(&mut *store, track, &image).unwrap();
                    expected.insert(track, image);
                }
                drop(store);
                let mut store = open(&path, None, Access::ReadOnly).unwrap();
                for (track, image) in &expected {
                    assert!(read(&mut *store, *track).unwrap() == *image, "track {track}");
                }
            }
        }
    }
}

#[test]
fn a_new_disk_has_a_small_file_with_empty_tracks() {
    let directory = TestDirectory::new("small");
    let path = new_disk(&directory, Compression::Zlib, false);
    assert!(fs::metadata(&path).unwrap().len() < 10_000);
    let mut store = open(&path, None, Access::ReadOnly).unwrap();
    assert_eq!(store.geometry().cylinders, 100);
    assert_eq!(read(&mut *store, 20).unwrap(), empty_track(ONLY_RECORD_ZERO, (1, 5)));
    assert!(read(&mut *store, 0).unwrap().windows(4).any(|text| text == [0xE5, 0xD6, 0xD3, 0xF1]));
}

#[test]
fn a_program_that_writes_one_track_does_not_make_a_large_file() {
    let directory = TestDirectory::new("same");
    let path = new_disk(&directory, Compression::None, false);
    let mut store = open(&path, None, Access::ReadWrite).unwrap();
    for number in 0..2000_u32 {
        let mut builder = TrackBuilder::new(0, 1);
        builder.record(&[], &[number as u8; 20_000]);
        write(&mut *store, 1, &builder.end()).unwrap();
    }
    drop(store);
    assert!(fs::metadata(&path).unwrap().len() < 1_500_000);
}

#[test]
fn the_changes_of_a_read_only_disk_go_to_a_shadow_file() {
    let directory = TestDirectory::new("shadow");
    let path = new_disk(&directory, Compression::Zlib, false);
    let first = fs::read(&path).unwrap();
    let names = directory.0.join("disk_x.sha");
    let shadow = |sequence: u32| directory.0.join(format!("disk_{sequence}.sha"));
    let image = |record: u8| {
        let mut builder = TrackBuilder::new(2, 0);
        builder.record(&[], &[record; 1000]);
        builder.end()
    };

    let mut store = open(&path, Some(&names), Access::ReadOnly).unwrap();
    assert_eq!(store.file_count(), 2);
    let label = read(&mut *store, 0).unwrap();
    write(&mut *store, 30, &image(1)).unwrap();
    write(&mut *store, 31, &image(1)).unwrap();
    drop(store);
    assert!(fs::read(&path).unwrap() == first);

    // The second shadow file exists after this. Thus the first one does not change.
    let header = VolumeHeader::read(&path).unwrap();
    let base = Layer::open(&path, &header, false).unwrap();
    drop(CompressedImage::create_shadow(&shadow(2), &header, &base).unwrap());
    drop(base);
    let first_shadow = fs::read(shadow(1)).unwrap();
    let mut store = open(&path, Some(&names), Access::ReadWrite).unwrap();
    assert_eq!(store.file_count(), 3);
    write(&mut *store, 30, &image(2)).unwrap();
    write(&mut *store, 0, &empty_track(ONLY_RECORD_ZERO, (0, 0))).unwrap();
    drop(store);
    assert!(fs::read(shadow(1)).unwrap() == first_shadow);

    let mut store = open(&path, Some(&names), Access::PretendsToWrite).unwrap();
    assert_eq!(read(&mut *store, 30).unwrap(), image(2));
    assert_eq!(read(&mut *store, 31).unwrap(), image(1));
    assert_eq!(read(&mut *store, 0).unwrap(), empty_track(ONLY_RECORD_ZERO, (0, 0)));
    drop(store);
    let mut store = open(&path, None, Access::ReadOnly).unwrap();
    assert_eq!(read(&mut *store, 0).unwrap(), label);
    assert!(open(&shadow(1), None, Access::ReadOnly).is_err());
}

#[test]
fn a_shadow_file_belongs_to_its_disk() {
    let directory = TestDirectory::new("wrong-shadow");
    let path = new_disk(&directory, Compression::Zlib, false);
    let names = directory.0.join("s1");
    fs::copy(&path, &names).unwrap();
    let error = open(&path, Some(&names), Access::ReadOnly).err().unwrap();
    assert!(error.to_string().contains("not a shadow file"), "{error}");
}

#[test]
fn a_shadow_file_has_its_position_in_its_name() {
    // The separator of the directories is different on Windows. Thus compare paths, not text.
    let name = |path: &str| shadow_path(Path::new(path), 3);
    assert_eq!(name("shadow/disk_1.cckd"), Path::new("shadow/disk_3.cckd"));
    assert_eq!(name("sha.dow/disk*"), Path::new("sha.dow/disk3"));
}

#[test]
fn the_free_space_is_correct_after_a_sudden_end() {
    let directory = TestDirectory::new("sudden");
    let path = new_disk(&directory, Compression::Zlib, false);
    let mut state = 5;
    let mut images = Vec::new();
    let mut store = open(&path, None, Access::ReadWrite).unwrap();
    for track in 0..200 {
        images.push(random_track(track, &mut state));
        write(&mut *store, track, &images[track as usize]).unwrap();
    }
    drop(store);
    // The header shows that the changes are not complete, and its list is not correct.
    let header = VolumeHeader::read(&path).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    let start = super::super::header::HEADER_LENGTH;
    let second = &mut bytes[start..start + layout::SECOND_HEADER_LENGTH];
    let (mut values, format) =
        SecondHeader::from_bytes(header.is_large, (&*second).try_into().unwrap());
    values.options |= option::OPEN;
    values.free = FreeTotals { list: 512, total: 1, largest: 1, count: 9, reserved: 0 };
    second.copy_from_slice(&values.to_bytes(format));
    fs::write(&path, &bytes).unwrap();

    let mut store = open(&path, None, Access::ReadWrite).unwrap();
    for track in (0..200).step_by(3) {
        images[track as usize] = random_track(track, &mut state);
        write(&mut *store, track, &images[track as usize]).unwrap();
    }
    drop(store);
    let mut store = open(&path, None, Access::ReadOnly).unwrap();
    for (track, image) in images.iter().enumerate() {
        assert!(read(&mut *store, track as u32).unwrap() == *image, "track {track}");
    }
    drop(store);

    // A part of the file is missing.
    let length = fs::metadata(&path).unwrap().len();
    fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(length / 2).unwrap();
    assert!(open(&path, None, Access::ReadWrite).is_err());
}

#[test]
fn only_one_program_changes_a_disk() {
    let directory = TestDirectory::new("lock");
    let path = new_disk(&directory, Compression::Zlib, false);
    let first = open(&path, None, Access::ReadOnly).unwrap();
    let second = open(&path, None, Access::ReadOnly).unwrap();
    assert!(open(&path, None, Access::ReadWrite).is_err());
    drop((first, second));
    let _first = open(&path, None, Access::ReadWrite).unwrap();
    assert!(open(&path, None, Access::ReadOnly).is_err());
}

#[test]
fn an_incorrect_track_is_an_error() {
    let directory = TestDirectory::new("incorrect");
    let path = new_disk(&directory, Compression::Zlib, false);
    let mut store = open(&path, None, Access::ReadWrite).unwrap();
    assert!(write(&mut *store, 1, &[0; 100]).is_err());
}
