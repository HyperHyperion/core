// SPDX-License-Identifier: QPL-1.0
// MAKETAPE.C   (c) Copyright Jay Moseley, CCP 2000
//              Create AWSTAPE image file
//
// This program is placed in the public domain and may be freely used
// and incorporated into derived works so long as attribution to the
// original authorship remains in any distributed copies of the C source.
// /Jay Moseley/ January, 2008
// Translated to Rust from maketape.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! New data sets on a tape from files of the host.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use hh_devices::tape::{Item, TapeImage};
use hh_text::CodePage;

use super::{LABEL_LENGTH, TapeOptions, write_new};
use crate::cms::read_line;
use crate::{Date, invalid};

/// The largest number of bytes in a block.
const MAXIMUM_BLOCK: usize = 65535;
/// A real drive does not read a block with fewer bytes.
const MINIMUM_BLOCK: usize = 18;
/// The number of characters in the field for the name of a data set.
const NAME_LENGTH: usize = 17;

/// A file of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The name.
    pub path: PathBuf,
    /// The file does not contain lines of text. Its data do not change.
    pub is_binary: bool,
}

/// The labels of a new tape.
#[derive(Clone, Debug)]
pub struct NewLabels {
    /// The name of the tape.
    pub volume: String,
    /// The name of the data set.
    pub dataset: String,
    /// The day of today.
    pub created: Date,
    /// The labels have the character set ASCII.
    pub is_ascii: bool,
}

/// The description of a new tape.
#[derive(Clone, Debug)]
pub struct NewTape {
    /// The labels. Without them, the tape contains only the data and tape marks.
    pub labels: Option<NewLabels>,
    /// The number of bytes in a record.
    pub record_length: usize,
    /// The number of records in a block.
    pub blocking: usize,
    /// Each file becomes a data set. Without this, one data set contains all files.
    pub is_separate: bool,
}

/// Makes a new tape with the data of files.
///
/// A line becomes a record. Blanks fill a short line, and a long line loses its end. The last
/// block of a binary file can have a record that is not complete.
///
/// The result has the number of blocks in each data set.
///
/// - `path`: the name of the new file. A file that exists is an error.
/// - `options`: the format of the new file.
/// - `page`: the character sets.
/// - `tape`: the description.
/// - `sources`: the files.
pub fn build_tape(
    path: &Path,
    options: TapeOptions,
    page: &'static CodePage,
    tape: &NewTape,
    sources: &[Source],
) -> io::Result<Vec<u32>> {
    let NewTape { labels, record_length, blocking, is_separate } = tape;
    let block_length = record_length.saturating_mul(*blocking);
    if *record_length < MINIMUM_BLOCK || !(MINIMUM_BLOCK..=MAXIMUM_BLOCK).contains(&block_length) {
        return Err(invalid(format!(
            "a record must have {MINIMUM_BLOCK} bytes or more, and a block {MAXIMUM_BLOCK} bytes \
             or less"
        )));
    }
    if let Some(labels) = labels {
        labels.check()?;
    }
    let groups: Vec<_> = sources.chunks(if *is_separate { 1 } else { usize::MAX }).collect();
    write_new(path, options, page, |image| {
        let mut writer = Writer { image, page, tape, block: Vec::new(), blocks: 0 };
        if let Some(labels) = labels {
            writer.write_labels(&[labels.volume()])?;
        }
        let mut counts = Vec::new();
        for (number, sources) in (1..).zip(groups) {
            writer.write_dataset(number, sources)?;
            counts.push(std::mem::take(&mut writer.blocks));
        }
        writer.write_mark()?;
        Ok(counts)
    })
}

/// A label before a character set is selected.
type Text = [u8; LABEL_LENGTH];

/// Makes a label.
///
/// - `fields`: the position and the characters of each field.
fn label(fields: &[(usize, &str)]) -> Text {
    let mut label = [b' '; LABEL_LENGTH];
    for (start, text) in fields {
        label[*start..start + text.len()].copy_from_slice(text.as_bytes());
    }
    label
}

impl NewLabels {
    /// Makes sure that the system permits the names.
    fn check(&self) -> io::Result<()> {
        /// The characters that a name can have, with the letters and the digits.
        const NATIONAL: [char; 3] = ['@', '$', '#'];
        let is_letter = |letter: char| letter.is_ascii_alphabetic() || NATIONAL.contains(&letter);
        let is_usual = |letter: char| is_letter(letter) || letter.is_ascii_digit();
        if !(1..=6).contains(&self.volume.len()) || !self.volume.chars().all(is_usual) {
            return Err(invalid(format!("the tape name {} is not correct", self.volume)));
        }
        let is_part = |part: &str| {
            (1..=8).contains(&part.len())
                && part.starts_with(is_letter)
                && part.chars().all(|letter| is_usual(letter) || letter == '-')
        };
        if self.dataset.len() > NAME_LENGTH || !self.dataset.split('.').all(is_part) {
            return Err(invalid(format!("the data set name {} is not correct", self.dataset)));
        }
        Ok(())
    }

    /// Makes the first label of the tape.
    fn volume(&self) -> Text {
        let volume = self.volume.to_ascii_uppercase();
        let access = if self.is_ascii { (79, "1") } else { (10, "0") };
        label(&[(0, "VOL1"), (4, &volume), access])
    }

    /// Makes the two labels before or after a data set.
    ///
    /// - `kind`: the first three letters.
    /// - `number`: the number of the data set.
    /// - `tape`: the description of the tape.
    /// - `blocks`: the number of blocks. It is zero in the labels before the data set.
    fn dataset(&self, kind: &str, number: u32, tape: &NewTape, blocks: u32) -> [Text; 2] {
        /// The number of characters before a unique end of the name.
        const SHORT_NAME: usize = NAME_LENGTH - ".F0001".len();
        /// The system keeps a data set with this date.
        const NO_END: &str = " 99365";
        let mut name = self.dataset.to_ascii_uppercase();
        if tape.is_separate {
            name.truncate(SHORT_NAME);
            name = format!("{name}.F{number:04}");
        }
        let Date { year, day } = self.created;
        let century = match year.saturating_sub(2000) / 100 {
            _ if year < 2000 => " ".to_owned(),
            century => century.to_string(),
        };
        // The fields have a constant length, thus only the last digits of a large number stay.
        let first = [
            (3, "1"),
            (4, &name),
            (21, &self.volume.to_ascii_uppercase()),
            (27, "0001"),
            (31, &format!("{:04}", number % 10_000)),
            (41, &format!("{century}{:02}{day:03}", year % 100)),
            (47, NO_END),
            (53, if self.is_ascii { " " } else { "0" }),
            (54, &format!("{:06}", blocks % 1_000_000)),
        ];
        let second = [
            (3, "2"),
            (4, "F"),
            (5, &format!("{:05}", tape.record_length * tape.blocking)),
            (10, &format!("{:05}", tape.record_length)),
            // The density, and the position of the data set.
            (15, "30"),
            (17, "HYPER/TAPE"),
            (38, if tape.blocking == 1 { " " } else { "B" }),
        ];
        [&first[..], &second[..]].map(|fields| label(&[&[(0, kind)], fields].concat()))
    }
}

/// Writes the data sets.
struct Writer<'a> {
    image: &'a mut dyn TapeImage,
    page: &'static CodePage,
    tape: &'a NewTape,
    /// The records of the next block.
    block: Vec<u8>,
    /// The number of blocks in the data set.
    blocks: u32,
}

impl Writer<'_> {
    /// Writes labels.
    ///
    /// - `labels`: the labels.
    fn write_labels(&mut self, labels: &[Text]) -> io::Result<()> {
        let is_ascii = self.tape.labels.as_ref().is_some_and(|labels| labels.is_ascii);
        for label in labels {
            let mut label = *label;
            if !is_ascii {
                self.page.encode(&mut label);
            }
            self.image.write(Item::Block, &label)?;
        }
        Ok(())
    }

    /// Writes a tape mark.
    fn write_mark(&mut self) -> io::Result<()> {
        Ok(self.image.write(Item::Mark, &[])?)
    }

    /// Writes a data set with its labels.
    ///
    /// - `number`: the number of the data set, from 1.
    /// - `sources`: the files with its data.
    fn write_dataset(&mut self, number: u32, sources: &[Source]) -> io::Result<()> {
        let tape = self.tape;
        if let Some(labels) = &tape.labels {
            self.write_labels(&labels.dataset("HDR", number, tape, 0))?;
            self.write_mark()?;
        }
        for source in sources {
            let mut read = || {
                let mut input = BufReader::new(File::open(&source.path)?);
                if source.is_binary {
                    self.add_data(&mut input)
                } else {
                    self.add_lines(&mut input)
                }
            };
            read().map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", source.path.display()))
            })?;
        }
        self.end_block()?;
        self.write_mark()?;
        if let Some(labels) = &tape.labels {
            self.write_labels(&labels.dataset("EOF", number, tape, self.blocks))?;
            self.write_mark()?;
        }
        Ok(())
    }

    /// Adds the lines of a text.
    ///
    /// - `input`: the text.
    fn add_lines(&mut self, input: &mut dyn BufRead) -> io::Result<()> {
        let mut line = Vec::new();
        while read_line(input, &mut line)? {
            line.resize(self.tape.record_length, b' ');
            self.page.encode(&mut line);
            self.block.extend(&line);
            self.end_full_block()?;
        }
        Ok(())
    }

    /// Adds data without a conversion.
    ///
    /// - `input`: the data.
    fn add_data(&mut self, input: &mut dyn BufRead) -> io::Result<()> {
        let length = self.tape.record_length;
        loop {
            let count = input.take(length as u64).read_to_end(&mut self.block)?;
            if count == length {
                self.end_full_block()?;
                continue;
            }
            // A record after a record that is not complete would have an incorrect position.
            return if count == 0 { Ok(()) } else { self.end_block() };
        }
    }

    /// Writes the block if it has all of its records.
    fn end_full_block(&mut self) -> io::Result<()> {
        let is_full = self.block.len() >= self.tape.record_length * self.tape.blocking;
        if is_full { self.end_block() } else { Ok(()) }
    }

    /// Writes the block if it is not empty.
    fn end_block(&mut self) -> io::Result<()> {
        if !self.block.is_empty() {
            self.image.write(Item::Block, &self.block)?;
            self.block.clear();
            self.blocks += 1;
        }
        Ok(())
    }
}
