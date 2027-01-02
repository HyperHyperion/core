// SPDX-License-Identifier: QPL-1.0

//! Tests that make tapes and read their files.

mod common;

use std::fs;
use std::io;
use std::path::PathBuf;

use hh_devices::tape::{Compression, ImageOptions, Item, open};
use hh_text::CodePage;
use hh_volume::tape::{NewLabels, NewTape, Source, Tape, TapeOptions, build_tape, create_tape};
use hh_volume::{Date, RecordReader};

use common::Directory;

impl Directory {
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

/// The blocks of a file as text in the character set of the guest.
///
/// - `tape`: the tape.
/// - `number`: the number of the file, from 1.
fn read_text(tape: &mut Tape, number: u32) -> Vec<String> {
    let mut blocks = Vec::new();
    tape.select(number).unwrap();
    tape.read(&mut |block| {
        let mut block = block.to_vec();
        page().decode(&mut block);
        blocks.push(String::from_utf8(block).unwrap());
        Ok(())
    })
    .unwrap();
    blocks
}

#[test]
fn files_become_data_sets() {
    let directory = Directory::new("build");
    let source = |name: &str, contents: &[u8], is_binary| Source {
        path: directory.file(name, contents).into(),
        is_binary,
    };
    let sources = [
        source("a", b"first\r\n\na line with more than 20\nlast", false),
        source("b", &[7; 45], true),
    ];
    let labels = |dataset: &str, is_ascii| NewLabels {
        volume: "tape01".into(),
        dataset: dataset.into(),
        created: Date { year: 2024, day: 60 },
        is_ascii,
    };
    let build = |name: &str, tape: &NewTape| {
        build_tape(&directory.0.join(name), TapeOptions::default(), page(), tape, &sources)
    };
    let mut tape = NewTape {
        labels: Some(labels("my.long.name.x", false)),
        record_length: 20,
        blocking: 2,
        is_separate: true,
    };
    assert_eq!(build("a.aws", &tape).unwrap(), [2, 2]);
    let mut image = Tape::open(&directory.0.join("a.aws"), page()).unwrap();
    assert_eq!(image.name(), Some("TAPE01"));
    let datasets = image.datasets().unwrap();
    let names: Vec<_> = datasets.iter().map(|dataset| dataset.name.as_str()).collect();
    assert_eq!(names, ["MY.LONG.NAM.F0001", "MY.LONG.NAM.F0002"]);
    assert_eq!(datasets[0].created, Some(Date { year: 2024, day: 60 }));
    let format = datasets[1].format.unwrap();
    assert_eq!((format.format.to_string(), format.record_length), ("FB".into(), 20));
    assert_eq!(format.block_length, 40);
    let lines = [format!("{:40}", "first"), format!("{}{:20}", "a line with more tha", "last")];
    assert_eq!(read_text(&mut image, 2), lines);
    let files = image.files().unwrap();
    assert_eq!((files[4].shortest, files[4].longest), (5, 40));
    assert_eq!(files[5].labels[0].as_str()[54..60], *"000002");

    // One data set can contain both files. A tape without labels has only the data.
    tape = NewTape { labels: Some(labels("a", true)), is_separate: false, ..tape };
    assert_eq!(build("b.aws", &tape).unwrap(), [4]);
    let mut image = Tape::open(&directory.0.join("b.aws"), page()).unwrap();
    assert_eq!(image.datasets().unwrap()[0].name, "A");
    tape.labels = None;
    assert_eq!(build("c.aws", &tape).unwrap(), [4]);
    let mut image = Tape::open(&directory.0.join("c.aws"), page()).unwrap();
    assert_eq!(image.name(), None);
    assert_eq!(image.files().unwrap().len(), 1);

    for dataset in ["", "a..b", "1a", "a.b!", "toolong23", "a.more.than.17.ch"] {
        tape.labels = Some(labels(dataset, false));
        assert!(build("d.aws", &tape).is_err(), "{dataset}");
    }
    for (record_length, blocking) in [(17, 2), (80, 0), (80, 820)] {
        let tape = NewTape { labels: None, record_length, blocking, is_separate: false };
        assert!(build("d.aws", &tape).is_err());
    }
}
