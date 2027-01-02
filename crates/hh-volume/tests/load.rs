// SPDX-License-Identifier: QPL-1.0

//! Tests that make a disk from files, and read its data sets again.

use std::fs;
use std::io;
use std::path::PathBuf;

use hh_devices::disk::Compression;
use hh_devices::disk::create::Format;
use hh_text::CodePage;
use hh_volume::{
    Dataset, Date, NewVolume, Organization, Position, Volume, correct_transfers, load,
};

/// A directory for the files of a test. The test removes it at its end.
struct Directory(PathBuf);

impl Directory {
    /// Makes the directory.
    ///
    /// - `name`: the name of the test.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-load-{}-{name}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Writes a file, and returns its name.
    ///
    /// - `name`: the name in the directory.
    /// - `contents`: the contents.
    fn file(&self, name: &str, contents: &[u8]) -> String {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// Makes a disk from its description, and opens it.
    ///
    /// - `description`: the description.
    /// - `format`: the format of the image.
    fn load(&self, description: &str, format: Format) -> io::Result<Volume> {
        let path = self.0.join("disk");
        let _ = fs::remove_file(&path);
        let created = Date { year: 2024, day: 60 };
        let options = NewVolume { format, with_alternates: false, created, page: page() };
        let files = load(&description.parse()?, &path, options)?;
        assert_eq!(files, [path.as_path()]);
        Volume::open(&path, None, page())
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

/// Reads all blocks of a data set. The result has one vector for each block.
///
/// - `volume`: the disk.
/// - `dataset`: the data set.
fn blocks(volume: &mut Volume, dataset: &Dataset) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    volume
        .read(dataset, &mut |block| {
            found.push(block.to_vec());
            Ok(())
        })
        .unwrap();
    found
}

/// Makes a block of a library with its address on a disk with 10 tracks in a cylinder.
///
/// - `track`: the number of the track from the start of the disk.
/// - `record`: the number of the record.
/// - `key`, `data`: the contents.
fn block(track: u16, record: u8, key: &[u8], data: &[u8]) -> Vec<u8> {
    let [cylinder, head] = [track / 10, track % 10].map(u16::to_be_bytes);
    let length = (data.len() as u16).to_be_bytes();
    let header = [&[0; 4][..], &cylinder, &head, &[record, key.len() as u8], &length];
    [&header.concat(), key, data].concat()
}

/// Makes the records of the program IEBCOPY from a library. It has the tracks 25 to 27 and 40 to
/// 41 of its disk. Its blocks have 1000 bytes, and the format U.
///
/// - `entries`: the entries of the directory: the name, and the bytes after it.
/// - `blocks`: the blocks of the members.
fn unload(entries: &[(&str, &[u8])], blocks: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut description = vec![0; 56];
    description[1..4].copy_from_slice(&[0xCA, 0x6D, 0x0F]);
    description[4..11].copy_from_slice(&[0x02, 0, 0x03, 0xE8, 0, 0, 0xC0]);
    description[27] = 10;
    let mut extents = vec![0; 276];
    extents[0] = 2;
    for (start, cylinder, head, tracks) in [(16, 2, 5, 3), (32, 4, 0, 2)] {
        extents[start + 7] = cylinder;
        extents[start + 9] = head;
        extents[start + 15] = tracks;
    }
    let mut directory = vec![0; 2];
    for (name, data) in entries {
        directory.extend(guest(&format!("{name:8}")));
        directory.extend(*data);
    }
    directory.extend([0xFF; 8]);
    directory.extend([0; 4]);
    directory[1] = directory.len() as u8;
    directory.resize(256, 0);
    let mut records = vec![description, extents, block(25, 1, &[0xFF; 8], &directory)];
    records.push(vec![0; 12]);
    records.extend(blocks);
    records
}

/// The records of a small library.
///
/// - The member `LIST` has two blocks with text, and a list with their addresses between them.
/// - The member `ONE` has one block, and the alias `SAME`.
fn unloaded() -> Vec<Vec<u8>> {
    let entries: [(&str, &[u8]); 3] = [
        // The user field has the address of the first block, and of the list with its length.
        ("LIST", &[0, 1, 5, 2 << 5 | 4, 0, 1, 5, 0, 0, 3, 1, 2]),
        ("ONE", &[0, 4, 1, 0]),
        ("SAME", &[0, 4, 1, 0x80]),
    ];
    // The old data set has gaps between the blocks.
    let blocks = vec![
        block(26, 5, b"", &[0x11; 1000]),
        [block(40, 1, b"", &[0, 1, 5, 0, 0, 3, 2, 0]), block(40, 2, b"", &[0x22; 1000])].concat(),
        block(40, 3, b"", b""),
        block(41, 1, b"", &[0x33; 1000]),
        block(41, 2, b"", b""),
    ];
    unload(&entries, blocks)
}

/// Makes a file of the command TRANSMIT.
///
/// - `records`: the records of the program IEBCOPY.
fn transmission(records: &[Vec<u8>]) -> Vec<u8> {
    /// Adds a record. Its segments have 255 bytes or less.
    ///
    /// - `file`: the file.
    /// - `kind`: the bit of a control record.
    /// - `record`: the record.
    fn add(file: &mut Vec<u8>, kind: u8, record: &[u8]) {
        let count = record.len().div_ceil(253);
        for (number, segment) in record.chunks(253).enumerate() {
            let first = if number == 0 { 0x80 } else { 0 };
            let last = if number + 1 == count { 0x40 } else { 0 };
            file.extend([segment.len() as u8 + 2, kind | first | last]);
            file.extend(segment);
        }
    }
    /// Makes a description of a file with the name of the program.
    ///
    /// - `number`: the number of the file.
    /// - `program`: the name.
    fn description(number: u8, program: &str) -> Vec<u8> {
        let name = guest(program);
        let field = [&[0x10, 0x28, 0, 1, 0, name.len() as u8], &name[..]].concat();
        // A field with two values comes before the name.
        let other = [0x00, 0x3C, 0, 2, 0, 1, 7, 0, 1, 8];
        [&guest("INMR02")[..], &[0, 0, 0, number], &other, &field].concat()
    }
    const CONTROL: u8 = 0x20;
    let mut file = Vec::new();
    // The first file is a message to the user.
    for record in [guest("INMR01"), description(1, "MESSAGE"), description(2, "IEBCOPY")] {
        add(&mut file, CONTROL, &record);
    }
    add(&mut file, CONTROL, &guest("INMR03"));
    add(&mut file, 0, &guest("A MESSAGE"));
    add(&mut file, CONTROL, &guest("INMR03"));
    records.iter().for_each(|record| add(&mut file, 0, record));
    add(&mut file, CONTROL, &guest("INMR06"));
    file
}

#[test]
fn a_library_gets_new_addresses() {
    let directory = Directory::new("library");
    let old = directory.file("old", &unloaded().concat());
    let sent = directory.file("sent", &transmission(&unloaded()));
    let description =
        format!("lib001 2311 9\nuser.old vs {old} trk 5\nuser.sent xmit {sent} cyl\n");
    let compressed = Format { compression: Some(Compression::Zlib), is_large: false };
    for format in [Format::default(), compressed] {
        let mut volume = directory.load(&description, format).unwrap();
        assert_eq!(volume.name(), "LIB001");
        for (name, tracks) in [("USER.OLD", 5), ("USER.SENT", 10)] {
            let library = volume.dataset(name).unwrap();
            assert_eq!(library.organization, Organization::Partitioned);
            assert_eq!((library.format.to_string(), library.block_length), ("U".into(), 1000));
            assert_eq!((library.tracks(), library.used_tracks()), (tracks, 2));
            assert_eq!(library.created.unwrap().to_string(), "2024-02-29");

            let members = volume.members(&library).unwrap();
            let [list, one, same] = &members[..] else { panic!("{members:?}") };
            assert_eq!((list.name.as_str(), one.name.as_str()), ("LIST", "ONE"));
            assert_eq!((same.name.as_str(), same.is_alias), ("SAME", true));
            assert_eq!(one.start, Position { track: 1, record: 1 });
            assert_eq!(same.start, one.start);
            // The directory has the first two records. The blocks of the first member follow
            // on the same track, and the second member is on the next track.
            assert_eq!(list.start, Position { track: 0, record: 3 });
            assert_eq!(list.user, [0, 0, 3, 0, 0, 0, 4, 2]);
            let mut read = |member| {
                let mut found = Vec::new();
                let mut keep = |block: &[u8]| {
                    found.push(block.to_vec());
                    Ok(())
                };
                volume.read_member(&library, member, &mut keep).unwrap();
                found
            };
            let addresses = vec![0, 0, 3, 0, 0, 0, 5, 0];
            assert_eq!(read(list), [vec![0x11; 1000], addresses, vec![0x22; 1000]]);
            assert_eq!(read(one), [vec![0x33; 1000]]);
        }
    }
}

#[test]
fn each_method_makes_a_data_set() {
    let directory = Directory::new("methods");
    let cards = directory.file("cards", &[[0xC1; 80], [0xC2; 80], [0xC3; 80]].concat());
    let keys = directory.file("keys", b"k1one k2two k3");
    let description = format!(
        "sysres 3330 20\n\
         sys1.cards seq {cards} trk 2 1 0 ps fb 80 160\n\
         sys1.keys seq {keys} trk 1 0 0 da f 6 6 2\n\
         sys1.lib empty cyl 1 0 3 po u 0 1000\n\
         sys1.logrec dip trk 2 0 0 ps u 0 1944\n\
         sysctlg cvol trk 1\n\
         sysvtoc vtoc trk 2\n"
    );
    let mut volume = directory.load(&description, Format::default()).unwrap();
    let datasets = volume.datasets().unwrap();
    let extents: Vec<_> = datasets
        .iter()
        .map(|dataset| (dataset.name.as_str(), dataset.extents[0].first, dataset.tracks()))
        .collect();
    let expected = [
        ("SYS1.CARDS", 1, 2),
        ("SYS1.KEYS", 3, 1),
        ("SYS1.LIB", 19, 19),
        ("SYS1.LOGREC", 38, 2),
        ("SYSCTLG", 40, 1),
    ];
    assert_eq!(extents, expected);

    let [cards, keys, library, log, catalog] = <[Dataset; 5]>::try_from(datasets).unwrap();
    // The last block is not full, and the end of the file comes after it.
    assert_eq!(blocks(&mut volume, &cards), [[[0xC1; 80], [0xC2; 80]].concat(), vec![0xC3; 80]]);
    assert_eq!(cards.last, Some(Position { track: 0, record: 3 }));
    assert_eq!((keys.organization, keys.key_length), (Organization::Direct, 2));
    assert_eq!(keys.last, Some(Position { track: 0, record: 4 }));
    assert!(volume.members(&library).unwrap().is_empty());
    assert_eq!(library.last, Some(Position { track: 0, record: 4 }));
    let log = &blocks(&mut volume, &log)[0];
    // The log starts with the addresses of its first and of its last track.
    assert_eq!(log[..10], [0xFF, 0xFF, 0, 2, 0, 0, 0, 2, 0, 1]);
    // A track has 28 blocks of the catalog. The label shows that the catalog has its format.
    assert_eq!(catalog.last, Some(Position { track: 0, record: 0xFF }));
}

#[test]
fn an_error_does_not_leave_a_file() {
    let directory = Directory::new("errors");
    let mut damaged = unloaded();
    damaged[4][8] = 6;
    let damaged = directory.file("damaged", &damaged.concat());
    let text = directory.file("text", &[b'x'; 400]);
    for (line, message) in [
        ("a empty trk 31".to_owned(), "the disk is too small"),
        ("a seq missing trk 1 0 0 ps f 80".to_owned(), "missing"),
        (format!("a seq {text} trk 1 0 0 po f 80"), "the organization must be PS or DA"),
        (format!("a seq {text} trk 1 0 0 ps f 80 90"), "the length of a block"),
        (format!("a seq {text} trk 1 0 0 ps f 4000"), "too long for a track"),
        (format!("a seq {text} trk 1 0 0 ps f 4"), "the data need more than 1 tracks"),
        (format!("a vs {text}"), "the file does not contain the data of the program IEBCOPY"),
        (format!("a vs {damaged}"), "the block 5 on the track 1 is missing"),
        (format!("a xmit {text}"), "the segments of the file"),
        ("a empty\nb vtoc trk 0".to_owned(), "the table of contents needs 1 tracks"),
    ] {
        let description = format!("vol001 2311 3\n{line}");
        let Err(error) = directory.load(&description, Format::default()) else {
            panic!("{line} is not an error")
        };
        assert!(error.to_string().contains(message), "{line}: {error}");
        assert!(!directory.0.join("disk").exists(), "{line}");
    }
}

#[test]
fn a_file_with_members_is_complete_or_an_error() {
    let directory = Directory::new("incomplete");
    let records = unloaded();
    for (method, file) in [("vs", records.concat()), ("xmit", transmission(&records))] {
        // Without the last blocks, a file of IEBCOPY is a library with fewer members.
        for length in (0..file.len()).step_by(41) {
            let name = directory.file("part", &file[..length]);
            let result = directory.load(&format!("a 2311 3\nb {method} {name}"), Format::default());
            assert!(method == "vs" || result.is_err(), "{length}");
        }
    }
}

#[test]
fn the_parts_of_the_supervisor_get_the_correct_addresses() {
    /// Makes a program. It ends with its list, the number 019 and the position of the list.
    ///
    /// - `list`: the list.
    fn program(list: &[u8]) -> Vec<u8> {
        let mut program = [&[0x99; 8], list].concat();
        program.resize(program.len().next_multiple_of(8) + 4, 0);
        program.extend(guest("019"));
        program.push(1);
        program
    }
    /// Makes the data of the directory for a program.
    ///
    /// - `position`: the track and the record of the program.
    /// - `length`: the number of bytes.
    fn entry([track, record]: [u8; 2], length: usize) -> Vec<u8> {
        let mut entry = vec![0, track, record, 1 << 5 | 8, 0, track, record];
        entry.extend([0, 0, 0, 0, 0, 1, 0, 0, 0, length as u8, 0, length as u8, 0]);
        entry
    }
    let first = program(
        &[&guest("0A")[..], &[9; 4], &[0xFF; 2], &guest("  "), &[9; 4], &guest("1B"), &[9; 4]]
            .concat(),
    );
    // The part is in the library, but the entry before it is not.
    let second = program(&[&guest("7A")[..], &[9; 4], &guest("1B"), &[9; 4], &[0; 2]].concat());
    // The position of the list is after the end of the program.
    let mut damaged = program(&[]);
    *damaged.last_mut().unwrap() = 200;
    let (first_entry, second_entry) = (entry([1, 1], first.len()), entry([1, 3], second.len()));
    let damaged_entry = entry([1, 5], damaged.len());
    let entries = [
        ("IFG0190A", &second_entry[..]),
        ("IGC0001I", &first_entry),
        ("IGG0191B", &damaged_entry),
        ("OTHER", &[0, 1, 1, 0]),
    ];
    let blocks = [(1, &first), (3, &second), (5, &damaged)]
        .iter()
        .flat_map(|(record, data)| [block(26, *record, b"", data), block(26, record + 1, b"", b"")])
        .collect();
    let directory = Directory::new("supervisor");
    let file = directory.file("library", &unload(&entries, blocks).concat());
    let description = format!("sysres 2311 3\nsys1.svclib vs {file}");
    drop(directory.load(&description, Format::default()).unwrap());

    let path = directory.0.join("disk");
    let corrections = correct_transfers(&path, None, page()).unwrap();
    let shown: Vec<_> = corrections
        .transfers
        .iter()
        .map(|transfer| {
            let new = transfer.new.map(|new| new.to_string()).unwrap_or_default();
            format!("{} {} {} {new}", transfer.from, transfer.to, transfer.old)
        })
        .collect();
    // The new positions start after the two blocks of the directory.
    let expected = [
        "IFG0190A IFG0197A 09090909 ",
        "IFG0190A IFG0191B 09090909 ",
        "IGC0001I IFG0190A 09090909 00000504",
        "IGC0001I IGG0191B 09090909 00000702",
    ];
    assert_eq!(shown, expected);
    let [(name, reason)] = &corrections.problems[..] else { panic!("{corrections:?}") };
    assert_eq!(name, "IGG0191B");
    assert!(reason.contains("correct end"), "{reason}");

    // The disk has the changes, and the second run finds nothing to do.
    let corrections = correct_transfers(&path, None, page()).unwrap();
    assert!(corrections.transfers.iter().all(|transfer| !transfer.is_wrong()));
    assert_eq!(corrections.transfers[2].old.to_string(), "00000504");
}
