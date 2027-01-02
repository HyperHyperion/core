// SPDX-License-Identifier: QPL-1.0

//! Tests that make tapes and read their files.

use std::fs;
use std::io;
use std::path::PathBuf;

use hh_devices::tape::{Compression, ImageOptions, Item, open};
use hh_text::CodePage;
use hh_volume::RecordReader;
use hh_volume::tape::{Tape, TapeOptions, create_tape};

/// A directory for the files of a test. The test removes it at its end.
struct Directory(PathBuf);

impl Directory {
    /// Makes the directory.
    ///
    /// - `name`: the name of the test.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-tape-{}-{name}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Makes a tape.
    ///
    /// - `name`: the name of the file.
    /// - `files`: the blocks of each file. A tape mark comes after each file.
    fn tape(&self, name: &str, files: &[Vec<Vec<u8>>]) -> PathBuf {
        let path = self.0.join(name);
        let mut image = open(&path, &ImageOptions::default()).unwrap();
        for file in files {
            file.iter().for_each(|block| image.write(Item::Block, block).unwrap());
            image.write(Item::Mark, &[]).unwrap();
        }
        path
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

/// Makes a label in the character set of the guest.
///
/// - `parts`: the position and the text of each field.
fn label(parts: &[(usize, &str)]) -> Vec<u8> {
    let mut label = vec![b' '; 80];
    for (start, text) in parts {
        label[*start..start + text.len()].copy_from_slice(text.as_bytes());
    }
    page().encode(&mut label);
    label
}

/// Makes the files of a tape with two data sets. The second one has no second label.
fn labeled() -> Vec<Vec<Vec<u8>>> {
    let first = [(4, "USER.VARIABLE"), (21, "TAPE01"), (41, " 99365"), (47, "024060")];
    let format = [(4, "V"), (5, "00000"), (10, "00100"), (38, "R"), (70, "     40000")];
    let with = |name, fields: &[(usize, &str)]| label(&[&[(0, name)], fields].concat());
    // A record has two parts, and the block has the long form of its length.
    let block = [&[0x80, 0, 0, 18][..], &[0, 7, 0, 0], b"one", &[0, 7, 1, 0], b"tw-"].concat();
    let next = [&[0, 10, 0, 0][..], &[0, 6, 2, 0], b"oo"].concat();
    vec![
        vec![
            label(&[(0, "VOL1TAPE01"), (41, "OWNER")]),
            with("HDR1", &first),
            with("HDR2", &format),
        ],
        vec![block, next],
        vec![with("EOF1", &first), with("EOF2", &format)],
        vec![label(&[(0, "HDR1SECOND")])],
        vec![],
        vec![label(&[(0, "EOF1SECOND")])],
        vec![],
    ]
}

#[test]
fn the_labels_describe_the_data_sets() {
    let directory = Directory::new("labels");
    let path = directory.tape("a.aws", &labeled());
    let mut tape = Tape::open(&path, page()).unwrap();
    assert_eq!((tape.name(), tape.format()), (Some("TAPE01"), "AWS"));
    let datasets = tape.datasets().unwrap();
    let [first, second] = &datasets[..] else { panic!("{datasets:?}") };
    assert_eq!((first.number, first.name.as_str()), (1, "USER.VARIABLE"));
    assert_eq!(first.created.unwrap().to_string(), "1999-12-31");
    assert_eq!(first.expires.unwrap().to_string(), "2024-02-29");
    let format = first.format.unwrap();
    assert_eq!((format.format.to_string(), format.record_length), ("VBS".into(), 100));
    assert_eq!(format.block_length, 40000);
    assert_eq!((second.number, second.name.as_str()), (2, "SECOND"));
    assert_eq!((second.created, second.format), (None, None));

    assert_eq!(tape.dataset(1).unwrap(), *first);
    let mut reader = RecordReader::with_format(format.format, 100);
    let mut records = Vec::new();
    tape.read(&mut |block| {
        reader.read(block, &mut |record| {
            records.push(String::from_utf8(record.to_vec()).unwrap());
            Ok(())
        })
    })
    .unwrap();
    assert_eq!(records, ["one", "tw-oo"]);
    for number in [0, 3, 9] {
        assert_eq!(tape.dataset(number).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}

#[test]
fn a_map_shows_each_file() {
    let directory = Directory::new("map");
    let mut ascii = b"VOL1".to_vec();
    ascii.resize(80, b' ');
    let files =
        [vec![ascii], vec![vec![1; 50], vec![2; 20]], vec![], vec![vec![3; 9]], vec![], vec![]];
    let path = directory.tape("a.fkt", &files);
    let mut tape = Tape::open(&path, page()).unwrap();
    assert_eq!((tape.name(), tape.format()), (Some(""), "FakeTape"));
    let files = tape.files().unwrap();
    let sizes: Vec<_> =
        files.iter().map(|file| (file.blocks, file.bytes, file.shortest, file.longest)).collect();
    assert_eq!(sizes, [(1, 80, 80, 80), (2, 70, 20, 50), (0, 0, 0, 0), (1, 9, 9, 9)]);
    assert_eq!(files[0].labels[0].as_str(), "VOL1");
    assert!(files[1].labels.is_empty());

    tape.select(4).unwrap();
    let mut blocks = Vec::new();
    tape.read(&mut |block| {
        blocks.push(block.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(blocks, [[3; 9]]);
}

#[test]
fn a_new_tape_has_the_labels_of_the_system() {
    let directory = Directory::new("new");
    let create = |file: &str, name| {
        create_tape(&directory.0.join(file), TapeOptions::default(), page(), name)
    };
    create("a.het", Some(("vol001", "me"))).unwrap();
    let mut tape = Tape::open(&directory.0.join("a.het"), page()).unwrap();
    assert_eq!((tape.name(), tape.format()), (Some("VOL001"), "HET"));
    assert!(tape.datasets().unwrap().is_empty());
    let files = tape.files().unwrap();
    assert_eq!(files[0].labels[0].as_str(), format!("VOL1{:37}ME", "VOL001"));
    assert_eq!(files[0].labels[1].as_str(), format!("HDR1{}", "0".repeat(76)));

    create("b.aws", None).unwrap();
    let mut tape = Tape::open(&directory.0.join("b.aws"), page()).unwrap();
    assert_eq!(tape.name(), None);
    assert!(tape.files().unwrap().is_empty());

    assert_eq!(create("b.aws", None).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    for (name, owner) in [("", ""), ("toolong", ""), ("a\u{e9}", ""), ("a", "more than 10")] {
        assert!(create("c.aws", Some((name, owner))).is_err());
    }
    assert!(!directory.0.join("c.aws").exists());
}

#[test]
fn a_copy_has_the_same_blocks() {
    let directory = Directory::new("copy");
    let path = directory.tape("a.aws", &labeled());
    let small = TapeOptions {
        compression: Some(Compression::Bzip2),
        level: Some(9),
        chunk_size: Some(4096),
    };
    let copy = |tape: &mut Tape, name: &str, format, most| {
        tape.copy(&directory.0.join(name), format, most).unwrap()
    };
    let mut tape = Tape::open(&path, page()).unwrap();
    tape.rewind();
    assert_eq!(copy(&mut tape, "b.het", small, None), 7);
    let mut tape = Tape::open(&directory.0.join("b.het"), page()).unwrap();
    tape.rewind();
    copy(&mut tape, "c.aws", TapeOptions::default(), None);
    let read = |name: &str| fs::read(directory.0.join(name)).unwrap();
    assert!(read("a.aws") == read("c.aws"));

    // The parts of a tape contain all of its files.
    tape.rewind();
    assert_eq!(copy(&mut tape, "d.aws", TapeOptions::default(), Some(3)), 3);
    assert_eq!(copy(&mut tape, "e.aws", TapeOptions::default(), None), 4);
    let mut part = Tape::open(&directory.0.join("d.aws"), page()).unwrap();
    assert_eq!(part.datasets().unwrap().len(), 1);

    // A tape that is not complete does not leave a copy.
    let mut damaged = read("a.aws");
    damaged.truncate(300);
    fs::write(directory.0.join("f.aws"), damaged).unwrap();
    let mut tape = Tape::open(&directory.0.join("f.aws"), page());
    if let Ok(tape) = &mut tape {
        tape.rewind();
        assert!(tape.copy(&directory.0.join("g.aws"), TapeOptions::default(), None).is_err());
    }
    assert!(!directory.0.join("g.aws").exists());
}
