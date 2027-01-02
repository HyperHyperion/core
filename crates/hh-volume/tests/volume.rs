// SPDX-License-Identifier: QPL-1.0

//! Tests that read the data sets of a small disk.

use std::fs;
use std::io;
use std::path::PathBuf;

use hh_devices::disk::create::NewDisk;
use hh_devices::disk::model::DiskType;
use hh_devices::disk::track::TrackBuilder;
use hh_text::CodePage;
use hh_volume::{Dataset, Extent, Organization, Position, RecordReader, Volume};

/// The number of tracks in a cylinder of the disk.
const HEADS: u16 = 10;
/// The number of bytes before the first track in the file.
const HEADER: usize = 512;

/// A disk in a file. The test removes the file at its end.
struct TestDisk {
    path: PathBuf,
    track_size: usize,
}

impl TestDisk {
    /// Makes a disk with a volume label.
    ///
    /// - `name`: the name of the test.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-volume-{}-{name}", std::process::id()));
        let _ = fs::remove_file(&path);
        let disk_type = DiskType::named("2311").unwrap();
        let disk = NewDisk { cylinders: 4, ..NewDisk::new(disk_type, "TEST01") };
        disk.create(&path).unwrap();
        Self { path, track_size: disk.geometry().track_size }
    }

    /// Writes a track.
    ///
    /// - `number`: the number of the track from the start of the disk.
    /// - `records`: the key and the data of each record.
    fn write(&self, number: u16, records: &[(&[u8], &[u8])]) {
        let mut track = TrackBuilder::new(number / HEADS, number % HEADS);
        for (key, data) in records {
            track.record(key, data);
        }
        let mut file = fs::read(&self.path).unwrap();
        let start = HEADER + usize::from(number) * self.track_size;
        file[start..start + self.track_size].copy_from_slice(&track.finish(self.track_size));
        fs::write(&self.path, file).unwrap();
    }

    /// Writes the table of contents, which has one track.
    ///
    /// - `labels`: the key and the data of each label after the first one.
    fn write_contents(&self, labels: &[Label]) {
        let mut first = [0; 96];
        first[0] = 0xF4;
        first[61..71].copy_from_slice(&extent(0, 1, 1));
        let mut records: Vec<(&[u8], &[u8])> = vec![(&[4; 44], &first)];
        records.extend(labels.iter().map(|label| (&label.key[..], &label.data[..])));
        self.write(1, &records);
    }

    /// Opens the disk.
    fn open(&self) -> Volume {
        Volume::open(&self.path, None, page()).unwrap()
    }
}

impl Drop for TestDisk {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// A label in the table of contents.
struct Label {
    key: [u8; 44],
    data: [u8; 96],
}

impl Label {
    /// Makes the first label of a data set.
    ///
    /// - `name`: the name.
    /// - `organization`, `format`: the bytes of the label.
    /// - `lengths`: the number of bytes in a record and in a block.
    /// - `last`: the track and the record of the last block.
    /// - `extents`: the number of the first and of the last track of each extent.
    fn new(
        name: &str,
        (organization, format): (u8, u8),
        (record, block): (u16, u16),
        last: (u16, u8),
        extents: &[(u16, u16)],
    ) -> Self {
        let mut data = [0; 96];
        data[0] = 0xF1;
        data[9..12].copy_from_slice(&[124, 0, 60]);
        data[15] = extents.len() as u8;
        data[38] = organization;
        data[40] = format;
        data[42..44].copy_from_slice(&block.to_be_bytes());
        data[44..46].copy_from_slice(&record.to_be_bytes());
        data[54..56].copy_from_slice(&last.0.to_be_bytes());
        data[56] = last.1;
        for (sequence, &(first, last)) in extents.iter().take(3).enumerate() {
            data[61 + sequence * 10..][..10].copy_from_slice(&extent(sequence, first, last));
        }
        Self { key: guest(&format!("{name:44}")).try_into().unwrap(), data }
    }

    /// Makes the label with the extents after the third one.
    ///
    /// - `extents`: see [`Label::new`].
    fn more(extents: &[(u16, u16)]) -> Self {
        let (mut key, mut data) = ([0; 44], [0; 96]);
        key[..4].fill(3);
        data[0] = 0xF3;
        for (position, &(first, last)) in extents.iter().enumerate() {
            let bytes = extent(position + 3, first, last);
            // The key contains four extents, and the data contain the other ones.
            match position.checked_sub(4) {
                None => key[4 + position * 10..][..10].copy_from_slice(&bytes),
                Some(position) => data[1 + position * 10..][..10].copy_from_slice(&bytes),
            }
        }
        Self { key, data }
    }

    /// Sets the address of the next label on the track of the table of contents.
    ///
    /// - `record`: the number of the record.
    fn with_next(mut self, record: u8) -> Self {
        self.data[91..].copy_from_slice(&[0, 0, 0, 1, record]);
        self
    }
}

/// Makes the description of an extent.
///
/// - `sequence`: the sequence number.
/// - `first`, `last`: the numbers of the tracks.
fn extent(sequence: usize, first: u16, last: u16) -> [u8; 10] {
    let mut bytes = [1, sequence as u8, 0, 0, 0, 0, 0, 0, 0, 0];
    for (field, number) in
        [first / HEADS, first % HEADS, last / HEADS, last % HEADS].into_iter().enumerate()
    {
        bytes[2 + 2 * field..][..2].copy_from_slice(&number.to_be_bytes());
    }
    bytes
}

/// Returns the usual code page.
fn page() -> &'static CodePage {
    <&CodePage>::default()
}

/// Converts a text to the character set of the guest.
///
/// - `text`: the text.
fn guest(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    page().encode(&mut bytes);
    bytes
}

/// Reads the records of a data set.
///
/// - `volume`: the disk.
/// - `name`: the name of the data set.
fn read(volume: &mut Volume, name: &str) -> io::Result<Vec<Vec<u8>>> {
    let dataset = volume.dataset(name)?;
    let (mut reader, mut found) = (RecordReader::new(&dataset), Vec::new());
    volume.read(&dataset, &mut |block| {
        reader.read(block, &mut |record| {
            found.push(record.to_vec());
            Ok(())
        })
    })?;
    Ok(found)
}

/// Makes a block with records of variable length.
///
/// - `parts`: the position of the part in its record, and the data.
fn variable(parts: &[(u8, &[u8])]) -> Vec<u8> {
    let mut block = vec![0; 4];
    for (position, data) in parts {
        block.extend((data.len() as u16 + 4).to_be_bytes());
        block.extend([*position, 0]);
        block.extend(*data);
    }
    let length = block.len() as u16;
    block[..2].copy_from_slice(&length.to_be_bytes());
    block
}

#[test]
fn the_labels_describe_the_data_sets() {
    let disk = TestDisk::new("labels");
    let extents = [(10, 10), (12, 13), (15, 15), (17, 17), (19, 19), (21, 21), (23, 23), (25, 28)];
    disk.write_contents(&[
        Label::new("USER.LARGE", (0x40, 0x90), (80, 800), (3, 2), &extents).with_next(3),
        Label::more(&extents[3..]),
        Label::new("USER.EMPTY", (0x02, 0xC0), (0, 1000), (0, 0), &[]),
    ]);
    let mut volume = disk.open();
    assert_eq!(volume.name(), "TEST01");
    let datasets = volume.datasets().unwrap();
    let names: Vec<_> = datasets.iter().map(|dataset| dataset.name.as_str()).collect();
    assert_eq!(names, ["USER.EMPTY", "USER.LARGE"]);

    let [empty, large] = <[Dataset; 2]>::try_from(datasets).unwrap();
    assert_eq!((empty.organization, empty.tracks()), (Organization::Partitioned, 0));
    assert_eq!((empty.format.to_string(), empty.last), ("U".into(), None));
    assert_eq!(
        (large.organization, large.format.to_string()),
        (Organization::Sequential, "FB".into())
    );
    assert_eq!((large.record_length, large.block_length), (80, 800));
    assert_eq!(large.created.unwrap().to_string(), "2024-02-29");
    assert_eq!((large.expires, large.referenced), (None, None));
    assert_eq!((large.tracks(), large.used_tracks()), (12, 4));
    assert_eq!(large.extents.len(), extents.len());
    assert_eq!(large.extents[7], Extent { first: 25, tracks: 4 });
}

#[test]
fn a_sequential_data_set_has_its_records() {
    let disk = TestDisk::new("sequential");
    disk.write_contents(&[
        Label::new("FIXED", (0x40, 0x90), (2, 4), (2, 1), &[(10, 11), (20, 21)]),
        Label::new("NEVER.WRITTEN", (0x40, 0x90), (2, 4), (0, 0), &[(10, 11)]),
        Label::new("ENDS", (0x40, 0x90), (2, 4), (5, 1), &[(22, 22)]),
    ]);
    disk.write(10, &[(b"", b"aabb"), (b"", b"cc")]);
    // The data continue on the next track, and then in the next extent. The last record is old.
    disk.write(20, &[(b"", b"dd"), (b"", b"xx")]);
    disk.write(22, &[(b"", b"ee"), (b"", b""), (b"", b"xx")]);
    let mut volume = disk.open();
    assert_eq!(read(&mut volume, "fixed").unwrap(), [b"aa", b"bb", b"cc", b"dd"]);
    assert!(read(&mut volume, "NEVER.WRITTEN").unwrap().is_empty());
    assert_eq!(read(&mut volume, "ENDS").unwrap(), [b"ee"]);
    let error = read(&mut volume, "OTHER").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(error.to_string().contains("TEST01"));
}

#[test]
fn a_record_of_variable_length_can_have_parts() {
    let disk = TestDisk::new("variable");
    disk.write_contents(&[
        Label::new("VARIABLE", (0x40, 0x50), (20, 40), (0, 1), &[(10, 10)]),
        Label::new("SPANNED", (0x40, 0x58), (20, 40), (0, 3), &[(11, 11)]),
        Label::new("DAMAGED", (0x40, 0x50), (20, 40), (0, 1), &[(12, 12)]),
        Label::new("NO.START", (0x40, 0x58), (20, 40), (0, 1), &[(13, 13)]),
    ]);
    disk.write(10, &[(b"", &variable(&[(0, b"one"), (0, b""), (0, b"three")]))]);
    disk.write(
        11,
        &[
            (b"", &variable(&[(0, b"one"), (1, b"tw")])),
            (b"", &variable(&[(3, b"o-")])),
            (b"", &variable(&[(2, b"two"), (0, b"three")])),
        ],
    );
    let mut damaged = variable(&[(0, b"one")]);
    damaged[5] = 200;
    disk.write(12, &[(b"", &damaged)]);
    disk.write(13, &[(b"", &variable(&[(2, b"end")]))]);
    let mut volume = disk.open();
    let records =
        |texts: &[&str]| -> Vec<_> { texts.iter().map(|text| text.as_bytes().to_vec()).collect() };
    assert_eq!(read(&mut volume, "VARIABLE").unwrap(), records(&["one", "", "three"]));
    assert_eq!(read(&mut volume, "SPANNED").unwrap(), records(&["one", "two-two", "three"]));
    for name in ["DAMAGED", "NO.START"] {
        assert_eq!(read(&mut volume, name).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn a_directory_gives_the_members() {
    /// Makes an entry of a directory.
    ///
    /// - `name`: the name in the character set of the guest.
    /// - `start`: the track and the record of the first block.
    /// - `flags`: the alias bit, and the number of half words of the user.
    /// - `user`: the data of the user.
    fn entry(name: &[u8], start: (u8, u8), flags: u8, user: &[u8]) -> Vec<u8> {
        [name, &[0, start.0, start.1, flags], user].concat()
    }
    /// Makes a block of a directory.
    ///
    /// - `entries`: the entries.
    fn block(entries: &[Vec<u8>]) -> Vec<u8> {
        let entries = entries.concat();
        let mut block = vec![0; 256];
        block[..2].copy_from_slice(&(entries.len() as u16 + 2).to_be_bytes());
        block[2..2 + entries.len()].copy_from_slice(&entries);
        block
    }
    let disk = TestDisk::new("directory");
    disk.write_contents(&[
        Label::new("LIBRARY", (0x02, 0x80), (3, 3), (1, 4), &[(10, 11)]),
        Label::new("DAMAGED", (0x02, 0x80), (3, 3), (0, 1), &[(12, 12)]),
    ]);
    let binary = [&[1, 0x5F][..], &guest("AB    ")].concat();
    let first = block(&[
        entry(&guest("ALPHA   "), (1, 1), 1, &[7, 8]),
        entry(&guest("BETA    "), (1, 3), 0x80, &[]),
    ]);
    let second = block(&[entry(&binary, (1, 3), 0, &[]), entry(&[0xFF; 8], (0, 0), 0, &[])]);
    let key = [0xFF; 8];
    disk.write(10, &[(&key, &first), (&key, &second), (&key, &[0; 256]), (b"", b"")]);
    disk.write(11, &[(b"", b"one"), (b"", b""), (b"", b"two"), (b"", b"")]);
    let mut wrong = block(&[entry(&guest("ALPHA   "), (1, 1), 0, &[])]);
    wrong[1] = 9;
    disk.write(12, &[(&key, &wrong)]);

    let mut volume = disk.open();
    let library = volume.dataset("LIBRARY").unwrap();
    let members = volume.members(&library).unwrap();
    let found: Vec<_> =
        members.iter().map(|member| (member.name.as_str(), member.is_alias)).collect();
    // The first byte is not a character, and shows as its number.
    assert_eq!(found, [("ALPHA", false), ("BETA", true), ("%01^AB", false)]);
    assert_eq!(members[0].user, [7, 8]);
    assert_eq!(members[1].start, Position { track: 1, record: 3 });
    for (member, expected) in members.iter().zip([b"one", b"two", b"two"]) {
        let mut data = Vec::new();
        volume
            .read_member(&library, member, &mut |block| {
                data.extend_from_slice(block);
                Ok(())
            })
            .unwrap();
        assert_eq!(data, expected);
    }
    assert!(volume.read(&library, &mut |_| Ok(())).is_err());
    let damaged = volume.dataset("DAMAGED").unwrap();
    assert!(volume.members(&damaged).is_err());
}

#[test]
fn a_damaged_disk_is_an_error() {
    let disk = TestDisk::new("damaged");
    let error = disk.open().datasets().unwrap_err();
    assert_eq!(error.to_string(), "the disk does not have a table of contents");

    // The address of the next label is the label itself, and the extent is after the disk.
    let extents = [(10, 10), (11, 11), (400, 500), (13, 13)];
    let label = Label::new("CIRCLE", (0x20, 0x80), (1, 1), (0, 0), &extents).with_next(2);
    disk.write_contents(&[label]);
    let mut volume = disk.open();
    assert_eq!(volume.datasets().unwrap().len(), 1);
    assert!(read(&mut volume, "CIRCLE").is_err());
}
