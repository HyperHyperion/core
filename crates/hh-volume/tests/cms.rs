// SPDX-License-Identifier: QPL-1.0

//! Tests that write and read the files of CMS on a tape.

mod common;

use std::fs;
use std::io;

use hh_devices::tape::{ImageOptions, Item, open};
use hh_text::CodePage;
use hh_volume::cms::{
    CmsFile, CmsFormat, CmsItem, CmsReader, CmsTime, CmsWriter, Control, Statement,
};
use hh_volume::tape::{Tape, TapeOptions};

use common::Directory;

/// Returns the usual code page.
fn page() -> &'static CodePage {
    <&CodePage>::default()
}

const TIME: CmsTime = CmsTime { year: 2024, month: 2, day: 29, hour: 13, minute: 45, second: 59 };

impl Directory {
    /// Makes a tape from a control file. Returns the number of lines that are too long.
    ///
    /// - `name`: the name of the tape.
    /// - `format`: the format of the tape.
    /// - `control`: the control file.
    fn dump(&self, name: &str, format: CmsFormat, control: &Control) -> io::Result<usize> {
        let options = TapeOptions::default();
        CmsWriter::create(&self.0.join(name), options, format, page(), |writer| {
            let mut count = 0;
            for statement in &control.statements {
                let Statement::File(entry) = statement else {
                    writer.write_mark()?;
                    continue;
                };
                let (records, truncated) = entry.read()?;
                count += truncated;
                writer.write(&CmsFile {
                    name: entry.name.clone(),
                    file_type: entry.file_type.clone(),
                    mode: entry.mode.clone(),
                    modified: TIME,
                    records,
                })?;
            }
            Ok(count)
        })
    }

    /// Reads all parts of a tape.
    ///
    /// - `name`: the name of the tape.
    fn read(&self, name: &str) -> io::Result<Vec<CmsItem>> {
        let mut reader = CmsReader::open(&self.0.join(name), page())?;
        let mut items = Vec::new();
        while let Some(item) = reader.next()? {
            items.push(item);
        }
        Ok(items)
    }
}

#[test]
fn a_file_is_the_same_after_a_dump_and_a_load() {
    let directory = Directory::new("cms");
    // The records continue in the next block, also in the middle of their length.
    let lengths = [1, 797, 798, 799, 3997, 3998, 9000, 1];
    let structured: Vec<u8> = lengths
        .iter()
        .flat_map(|&length| [&(length as u16).to_be_bytes()[..], &vec![b'x'; length]].concat())
        .collect();
    let sources: [(&str, &[u8], &[u8]); 6] = [
        ("F 10 Text", b"one\r\n\nmore than 10\nlast", b"one\n\nmore than\nlast\n"),
        ("V T", b"one \n\nthree", b"one\n\nthree\n"),
        ("F 7 Binary", &[1; 9], &[1, 1, 1, 1, 1, 1, 1, 1, 1, 64, 64, 64, 64, 64]),
        ("V B", &[2; 70000], &[2; 70000]),
        ("V S", &structured, &structured),
        ("V B", b"", &[64]),
    ];
    let mut text = String::new();
    for (number, (format, contents, _)) in sources.iter().enumerate() {
        let path = directory.file(&format!("in{number}"), contents);
        text += &format!("file{number} data a1 {format} '{path}'\n@TM\n");
    }
    let control = Control::parse(&text, page()).unwrap();
    for (name, format) in [("a.aws", CmsFormat::Vmfplc2), ("b.het", CmsFormat::Tape)] {
        assert_eq!(directory.dump(name, format, &control).unwrap(), 1);
        let items = directory.read(name).unwrap();
        // There is a mark after each file, and then a second one.
        assert_eq!(items.len(), 2 * sources.len() + 1);
        let mut files = items.iter().filter_map(|item| match item {
            CmsItem::File(file) => Some(file),
            _ => None,
        });
        for (entry, (_, _, expected)) in control.entries().zip(sources) {
            let file = files.next().unwrap();
            assert!(entry.is_for(file));
            assert_eq!(file.mode, "A1");
            let second = if format == CmsFormat::Vmfplc2 { 59 } else { 0 };
            assert_eq!(file.modified, CmsTime { second, ..TIME });
            let mut output = Vec::new();
            entry.write(&file.records, &mut output).unwrap();
            assert!(output == expected, "{}", entry.name);
        }
    }
}

#[test]
fn the_blocks_have_the_format_of_cms() {
    let directory = Directory::new("cms-blocks");
    let path = directory.file("in", &[7; 4801]);
    let control = Control::parse(&format!("a b c F 1 B '{path}'"), page()).unwrap();
    let sizes = |name: &str| {
        let mut tape = Tape::open(&directory.0.join(name), page()).unwrap();
        tape.select(1).unwrap();
        let mut sizes = Vec::new();
        tape.read(&mut |block| {
            sizes.push((block[4], block.len()));
            Ok(())
        })
        .unwrap();
        sizes
    };
    directory.dump("a.aws", CmsFormat::Vmfplc2, &control).unwrap();
    assert_eq!(sizes("a.aws"), [(0xC8, 77), (0xC4, 4005), (0xC4, 1605)]);
    directory.dump("b.aws", CmsFormat::Tape, &control).unwrap();
    let data = [(0x40, 805); 7];
    assert_eq!(sizes("b.aws"), [&data[..], &[(0xD5, 805)]].concat());

    // The fields of this format are too small for such a file.
    fs::write(&path, [7; 65536]).unwrap();
    assert!(directory.dump("c.aws", CmsFormat::Tape, &control).is_err());
    assert!(!directory.0.join("c.aws").exists());
    directory.dump("c.aws", CmsFormat::Vmfplc2, &control).unwrap();
    let items = directory.read("c.aws").unwrap();
    let CmsItem::File(file) = &items[0] else { panic!("{items:?}") };
    assert_eq!((file.records.count(), file.records.units()), (65536, 82));
}

#[test]
fn a_damaged_tape_is_an_error() {
    let directory = Directory::new("cms-damaged");
    let path = directory.file("in", &[7; 9000]);
    let control = Control::parse(&format!("a b c F 1000 B '{path}'"), page()).unwrap();
    for (name, format) in [("a.aws", CmsFormat::Vmfplc2), ("b.aws", CmsFormat::Tape)] {
        directory.dump(name, format, &control).unwrap();
        let mut old = open(&directory.0.join(name), &ImageOptions::default()).unwrap();
        // The copy has an unknown block at its start, and does not have the last block.
        let copy = format!("copy-{name}");
        let mut new = open(&directory.0.join(&copy), &ImageOptions::default()).unwrap();
        new.write(Item::Block, b"abc").unwrap();
        let mut block = Vec::new();
        let count = if format == CmsFormat::Vmfplc2 { 3 } else { 12 };
        for _ in 0..count {
            assert_eq!(old.read(&mut block).unwrap(), Item::Block);
            new.write(Item::Block, &block).unwrap();
        }
        new.write(Item::Mark, &[]).unwrap();
        drop(new);
        let items = directory.read(&copy);
        if format == CmsFormat::Tape {
            assert_eq!(
                items.unwrap_err().to_string(),
                "the tape does not have the name of its last file"
            );
            continue;
        }
        let items = items.unwrap();
        let [CmsItem::Unknown, CmsItem::File(file), CmsItem::Mark] = &items[..] else {
            panic!("{items:?}")
        };
        let mut records = 0;
        let result = file.records.read(&mut |_| {
            records += 1;
            Ok(())
        });
        assert_eq!((records, result.is_err()), (8, true));
    }
}
