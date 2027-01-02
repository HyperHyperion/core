// SPDX-License-Identifier: QPL-1.0
// SLLIB.C      (C) Copyright Leland Lucius, 2000-2012
// HETGET.C     (C) Copyright Leland Lucius, 2000-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// HETGET.C     (C) Copyright Leland Lucius, 2000-2009
// HETINIT.C    (C) Copyright Leland Lucius, 2000-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// HETINIT.C    (C) Copyright Leland Lucius, 2000-2009
// TAPEMAP.C   (C) Copyright Jay Maynard, 2000-2012
// TAPESPLT.C  (C) Copyright Jay Maynard, 2000-2012
// Translated to Rust from sllib.c, hetget.c, hetinit.c, tapemap.c and tapesplt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The data sets on a tape.
//!
//! A tape mark ends each file. A tape with labels has three files for each data set: the labels
//! before it, its data, and the labels after it. The first label of the tape has its name.

mod build;

use std::io;
use std::path::Path;

use hh_devices::tape::{self, Compression, ImageOptions, Item, TapeError, TapeImage};
use hh_text::CodePage;

use crate::{Date, RecordFormat, invalid};

pub use build::{NewLabels, NewTape, Source, build_tape};

/// The number of bytes in a label.
const LABEL_LENGTH: usize = 80;
/// The number of files for a data set on a tape with labels.
const FILES: u32 = 3;

/// A file, which is the data between two tape marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TapeFile {
    /// The number of blocks.
    pub blocks: u64,
    /// The number of bytes in all blocks.
    pub bytes: u64,
    /// The number of bytes in the shortest block.
    pub shortest: usize,
    /// The number of bytes in the longest block.
    pub longest: usize,
    /// The labels at the start of the file.
    pub labels: Vec<Label>,
}

impl TapeFile {
    /// Counts a block.
    ///
    /// - `length`: the number of bytes.
    fn add(&mut self, length: usize) {
        self.shortest = if self.blocks == 0 { length } else { self.shortest.min(length) };
        self.longest = self.longest.max(length);
        self.blocks += 1;
        self.bytes += length as u64;
    }
}

/// A label: a block with 80 characters. The first four give its type, such as `HDR1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label(String);

impl Label {
    /// Reads a label. It is `None` if the block is not a label. A label can have the character
    /// set of the guest, or ASCII.
    ///
    /// - `block`: the block.
    /// - `page`: the character sets.
    fn new(block: &[u8], page: &CodePage) -> Option<Self> {
        let block: [u8; LABEL_LENGTH] = block.try_into().ok()?;
        let mut guest = block;
        page.decode(&mut guest);
        [guest, block].into_iter().find(|text| is_label(text)).map(|text| {
            // A character that is not ASCII becomes a point, thus each one has one byte.
            let character = |&byte: &u8| {
                if byte == b' ' || byte.is_ascii_graphic() { char::from(byte) } else { '.' }
            };
            Self(text.iter().map(character).collect())
        })
    }

    /// Returns true if the label has a type.
    ///
    /// - `name`: the type, such as `HDR1`.
    fn is(&self, name: &str) -> bool {
        self.0.starts_with(name)
    }

    /// Returns a field without the blanks at its end.
    ///
    /// - `start`: the position in the label.
    /// - `length`: the number of characters.
    fn field(&self, start: usize, length: usize) -> &str {
        self.0[start..start + length].trim_end()
    }

    /// Returns a field as a number. It is zero if the field is not a number.
    ///
    /// - `start`, `length`: see [`Label::field`].
    fn number(&self, start: usize, length: usize) -> u32 {
        self.field(start, length).trim_start().parse().unwrap_or(0)
    }

    /// Returns a date. It is `None` if the field does not have one.
    ///
    /// - `start`: the position in the label. The first character is the century: a blank for
    ///   1900, `0` for 2000, `1` for 2100.
    fn date(&self, start: usize) -> Option<Date> {
        let (year, day) =
            (self.0[start + 1..start + 3].parse::<u16>().ok()?, self.number(start + 3, 3));
        let century = self.0[start..=start].parse::<u16>().map_or(1900, |digit| 2000 + 100 * digit);
        (day != 0).then_some(Date { year: century + year, day: day as u16 })
    }

    /// Returns the characters.
    pub fn as_str(&self) -> &str {
        self.0.trim_end()
    }
}

/// Returns true if a block starts with the type of a label.
///
/// - `text`: the block in ASCII.
fn is_label(text: &[u8]) -> bool {
    /// The types, and the largest number after each of them.
    const TYPES: [(&[u8], u8); 6] = [
        (b"VOL", b'1'),
        (b"HDR", b'2'),
        (b"UHL", b'8'),
        (b"EOF", b'2'),
        (b"EOV", b'2'),
        (b"UTL", b'8'),
    ];
    TYPES.iter().any(|(name, last)| {
        text.strip_prefix(*name).is_some_and(|rest| (b'1'..=*last).contains(&rest[0]))
    })
}

/// The format of the records in a data set on a tape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapeFormat {
    /// The format.
    pub format: RecordFormat,
    /// The number of bytes in a record. It is zero if the records have different lengths.
    pub record_length: u32,
    /// The largest number of bytes in a block.
    pub block_length: u32,
}

impl Default for TapeFormat {
    /// The format that is correct for all data: each block is a record.
    fn default() -> Self {
        /// The byte of the format `U`.
        const UNDEFINED: u8 = 0xC0;
        Self { format: UNDEFINED.into(), record_length: 0, block_length: 0 }
    }
}

/// A data set on a tape with labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TapeDataset {
    /// The number of the data set on the tape, from 1.
    pub number: u32,
    /// The last 17 characters of the name.
    pub name: String,
    /// The day when a program made the data set.
    pub created: Option<Date>,
    /// The day after which a program can write on the data set.
    pub expires: Option<Date>,
    /// The format of the records. It is `None` if the tape does not have this label.
    pub format: Option<TapeFormat>,
}

impl TapeDataset {
    /// Reads the labels before a data set. It is `None` if they do not describe a data set.
    ///
    /// - `number`: the number of the data set.
    /// - `labels`: the labels.
    fn new(number: u32, labels: &[Label]) -> Option<Self> {
        /// The label of an empty tape has only zeros after its type.
        const EMPTY: char = '0';
        let first = labels.iter().find(|label| label.is("HDR1"))?;
        if first.0[4..].chars().all(|character| character == EMPTY) {
            return None;
        }
        let format = labels.iter().find(|label| label.is("HDR2")).map(|label| {
            // The letters are in three different fields. The letter R is for blocks with all
            // properties.
            let attribute = match label.field(38, 1) {
                "R" => "BS",
                attribute => attribute,
            };
            let letters = [label.field(4, 1), attribute, label.field(36, 1)].concat();
            let block_length = match label.number(5, 5) {
                // A longer number is in a different field.
                0 => label.number(70, 10),
                length => length,
            };
            let format = letters.parse().unwrap_or(TapeFormat::default().format);
            TapeFormat { format, record_length: label.number(10, 5), block_length }
        });
        Some(Self {
            number,
            name: first.field(4, 17).to_owned(),
            created: first.date(41),
            expires: first.date(47),
            format,
        })
    }
}

/// A tape.
pub struct Tape {
    image: Box<dyn TapeImage>,
    /// The name of the tape. It is `None` if the tape has no labels.
    name: Option<String>,
    page: &'static CodePage,
}

impl Tape {
    /// Opens a tape.
    ///
    /// - `path`: the name of the file.
    /// - `page`: the character sets of the host and of the guest.
    pub fn open(path: &Path, page: &'static CodePage) -> io::Result<Self> {
        let options = ImageOptions { is_read_only: true, page, ..ImageOptions::default() };
        let mut tape = Self { image: tape::open(path, &options)?, name: None, page };
        let labels = tape.labels()?;
        let label = labels.first().filter(|label| label.is("VOL1"));
        tape.name = label.map(|label| label.field(4, 6).to_owned());
        Ok(tape)
    }

    /// Returns the name of the tape. It is `None` if the tape has no labels.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Returns the name of the file format.
    pub fn format(&self) -> &'static str {
        self.image.format()
    }

    /// Moves to the start of the tape.
    pub fn rewind(&mut self) {
        self.image.rewind();
    }

    /// Reads the next item. The result is `None` at the end of the tape.
    ///
    /// - `block`: gets the data.
    pub(crate) fn next(&mut self, block: &mut Vec<u8>) -> io::Result<Option<Item>> {
        match self.image.read(block) {
            Ok(item) => Ok(Some(item)),
            Err(TapeError::Empty) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Reads the labels at the start of the tape or of a file. The tape is then at the next file.
    fn labels(&mut self) -> io::Result<Vec<Label>> {
        let (mut labels, mut block) = (Vec::new(), Vec::new());
        while self.next(&mut block)? == Some(Item::Block) {
            let Some(label) = Label::new(&block, self.page) else {
                self.skip_file()?;
                break;
            };
            labels.push(label);
        }
        Ok(labels)
    }

    /// Moves the tape after the next tape mark. The result is false at the end of the tape.
    fn skip_file(&mut self) -> io::Result<bool> {
        loop {
            match self.image.forward() {
                Ok(Item::Mark) => return Ok(true),
                Ok(Item::Block) => {}
                Err(TapeError::Empty) => return Ok(false),
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Moves the tape to a file.
    ///
    /// - `number`: the number of the file, from 1.
    fn find_file(&mut self, number: u32) -> io::Result<()> {
        self.image.rewind();
        for _ in 1..number {
            if !self.skip_file()? {
                let reason = format!("the tape does not have the file {number}");
                return Err(io::Error::new(io::ErrorKind::NotFound, reason));
            }
        }
        Ok(())
    }

    /// Reads the complete tape, and returns its files. A tape has two tape marks at its end, but
    /// data can follow them. The result does not contain the empty files at the end.
    pub fn files(&mut self) -> io::Result<Vec<TapeFile>> {
        self.image.rewind();
        let (mut files, mut file, mut block) = (Vec::new(), TapeFile::default(), Vec::new());
        while let Some(item) = self.next(&mut block)? {
            if item == Item::Mark {
                files.push(std::mem::take(&mut file));
                continue;
            }
            if file.labels.len() as u64 == file.blocks {
                file.labels.extend(Label::new(&block, self.page));
            }
            file.add(block.len());
        }
        files.push(file);
        let count = files.iter().rposition(|file| file.blocks != 0).map_or(0, |last| last + 1);
        files.truncate(count);
        Ok(files)
    }

    /// Returns the data sets of a tape with labels.
    pub fn datasets(&mut self) -> io::Result<Vec<TapeDataset>> {
        self.image.rewind();
        let mut datasets = Vec::new();
        for number in 1.. {
            let Some(dataset) = TapeDataset::new(number, &self.labels()?) else { break };
            datasets.push(dataset);
            if !(self.skip_file()? && self.skip_file()?) {
                break;
            }
        }
        Ok(datasets)
    }

    /// Finds a data set on a tape with labels, and moves the tape to its data.
    ///
    /// - `number`: the number of the data set, from 1.
    pub fn dataset(&mut self, number: u32) -> io::Result<TapeDataset> {
        let missing = || {
            let reason = format!("the tape does not have the data set {number}");
            io::Error::new(io::ErrorKind::NotFound, reason)
        };
        let before = number.checked_sub(1).ok_or_else(missing)?;
        self.find_file(before.saturating_mul(FILES).saturating_add(1)).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound { missing() } else { error }
        })?;
        TapeDataset::new(number, &self.labels()?).ok_or_else(missing)
    }

    /// Moves the tape to a file, and does not examine labels.
    ///
    /// - `number`: the number of the file, from 1.
    pub fn select(&mut self, number: u32) -> io::Result<()> {
        if number == 0 {
            return Err(invalid("the number of the first file is 1"));
        }
        self.find_file(number)
    }

    /// Gives each block of the file at the current position to a function.
    ///
    /// - `take`: the function.
    pub fn read(&mut self, take: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        let mut block = Vec::new();
        while self.next(&mut block)? == Some(Item::Block) {
            take(&block)?;
        }
        Ok(())
    }

    /// Writes files to a new tape, from the current position. Returns the number of files.
    ///
    /// - `path`: the name of the new file. A file that exists is an error.
    /// - `format`: the format of the new tape.
    /// - `most`: the largest number of files. Without it, the function copies all data.
    pub fn copy(&mut self, path: &Path, format: TapeOptions, most: Option<u32>) -> io::Result<u32> {
        write_new(path, format, self.page, |new| {
            let (mut files, mut block) = (0, Vec::new());
            while most != Some(files) {
                let Some(item) = self.next(&mut block)? else { break };
                new.write(item, &block)?;
                files += u32::from(item == Item::Mark);
            }
            Ok(files)
        })
    }
}

/// The format of a new tape.
#[derive(Clone, Copy, Debug, Default)]
pub struct TapeOptions {
    /// The compression method. Without it, the extension of the name selects the method.
    pub compression: Option<Compression>,
    /// The level of the compression, from 1 to 9.
    pub level: Option<u32>,
    /// The largest number of bytes in a part of a block.
    pub chunk_size: Option<usize>,
}

/// Makes a new tape without data.
///
/// - `path`: the name of the new file. A file that exists is an error.
/// - `format`: the format.
/// - `page`: the character sets.
/// - `name`: the name and the owner. Without them, the tape has no labels.
pub fn create_tape(
    path: &Path,
    format: TapeOptions,
    page: &'static CodePage,
    name: Option<(&str, &str)>,
) -> io::Result<()> {
    let labels = name.map(|(name, owner)| new_labels(name, owner)).transpose()?;
    write_new(path, format, page, |new| {
        match &labels {
            Some(labels) => {
                for label in labels {
                    let mut label = label.as_bytes().to_vec();
                    page.encode(&mut label);
                    new.write(Item::Block, &label)?;
                }
            }
            None => new.write(Item::Mark, &[])?,
        }
        Ok(new.write(Item::Mark, &[])?)
    })
}

/// Makes the two labels of an empty tape. The program IEHINITT of the system makes the same ones.
///
/// - `name`: the name of the tape.
/// - `owner`: the name of its owner.
fn new_labels(name: &str, owner: &str) -> io::Result<[String; 2]> {
    /// The characters that a name can have, with the letters and the digits.
    const SPECIAL: &str = " !\"%&'()*+,-./:;<=>?_@#$";
    let (name, owner) = (name.to_ascii_uppercase(), owner.to_ascii_uppercase());
    let is_correct = |text: &str, most: usize| {
        let is_usual = |letter: char| letter.is_ascii_alphanumeric() || SPECIAL.contains(letter);
        text.len() <= most && text.chars().all(is_usual)
    };
    if name.is_empty() || !is_correct(&name, 6) {
        return Err(invalid("the name of the tape must have 1 to 6 letters or digits"));
    }
    if !is_correct(&owner, 10) {
        return Err(invalid("the name of the owner must have 10 letters or digits or less"));
    }
    Ok([format!("VOL1{name:<37}{owner:<39}"), format!("HDR1{:0<76}", "")])
}

/// Makes a tape and writes to it. If there is an error, the function removes the file.
///
/// - `path`, `format`, `page`: see [`create_tape`].
/// - `write`: writes the contents.
pub(crate) fn write_new<T>(
    path: &Path,
    format: TapeOptions,
    page: &'static CodePage,
    write: impl FnOnce(&mut dyn TapeImage) -> io::Result<T>,
) -> io::Result<T> {
    let usual = ImageOptions::default();
    let options = ImageOptions {
        compression: format.compression,
        level: format.level.unwrap_or(usual.level),
        chunk_size: format.chunk_size.unwrap_or(usual.chunk_size),
        page,
        ..usual
    };
    std::fs::File::create_new(path)?;
    let result = tape::open(path, &options).and_then(|mut image| {
        // A new file has two tape marks. The new data replace them.
        image.erase()?;
        let result = write(&mut *image)?;
        image.synchronize()?;
        Ok(result)
    });
    if result.is_err() {
        // The first error is more important than an error here.
        let _ = std::fs::remove_file(path);
    }
    result
}
