// SPDX-License-Identifier: QPL-1.0
// OMATAPE.C    (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from omatape.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A tape on an optical disc, in the format of the product Optical Media Attach.
//!
//! A text file with the extension `tdf` describes the tape. Each line has the name of a file and
//! its format, or is a tape mark. The program can only read such a tape.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use hh_host::file::read_at;
use hh_text::CodePage;

use super::{Item, LONGEST_BLOCK, TapeError, TapeImage};

/// The number of bytes in the header of a block.
const HEADER: u64 = 16;
/// The text in each header.
const IDENTIFIER: [u8; 4] = *b"@HDF";
/// The length in the header of a tape mark.
const MARK: u32 = u32::MAX;
/// The character that ends a text file.
const END_OF_TEXT: u8 = 0x1A;

/// The format of a file on the tape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileFormat {
    /// The file has a header before each block.
    Headers,
    /// Each line is a block.
    Text,
    /// Each block has this number of bytes. The last block can be shorter.
    Fixed(u32),
}

/// A file on the tape. A tape mark follows each file.
struct Entry {
    path: PathBuf,
    format: FileFormat,
}

/// A block in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    offset: u64,
    length: u32,
}

/// The files and the additional tape marks of a tape. The mark is `None`.
type Entries = Vec<Option<Entry>>;

/// A tape on an optical disc.
pub(super) struct OpticalTape {
    entries: Entries,
    /// The position of the current file in `entries`. After the last file, the tape has only tape
    /// marks.
    current: usize,
    /// The current file.
    file: Option<File>,
    /// The blocks of the current file.
    blocks: Vec<Extent>,
    /// The current file has an error after the last block.
    is_damaged: bool,
    /// The position of the next block in `blocks`.
    next: usize,
    /// The blocks are text lines.
    is_text: bool,
    page: &'static CodePage,
}

impl OpticalTape {
    /// Reads the description of a tape, and opens its first file.
    ///
    /// - `path`: the name of the description.
    /// - `file`: the description.
    /// - `page`: the character sets of the host and of the guest.
    pub(super) fn open(path: &Path, mut file: File, page: &'static CodePage) -> io::Result<Self> {
        let mut text = String::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_string(&mut text)?;
        let folder = path.parent().unwrap_or(Path::new(""));
        let entries = read_description(&text, folder)
            .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))?;
        let mut tape = Self {
            entries,
            current: 0,
            file: None,
            blocks: Vec::new(),
            is_damaged: false,
            next: 0,
            is_text: false,
            page,
        };
        tape.enter(0)?;
        Ok(tape)
    }

    /// Makes a file the current one. The position is its start.
    ///
    /// - `index`: the position of the file in the description.
    fn enter(&mut self, index: usize) -> io::Result<()> {
        let (mut file, mut contents) = (None, Contents::default());
        if let Some(Some(entry)) = self.entries.get(index) {
            let describe = |error: io::Error| {
                io::Error::new(error.kind(), format!("{}: {error}", entry.path.display()))
            };
            let opened = File::open(&entry.path).map_err(describe)?;
            contents = find_blocks(&opened, entry.format).map_err(describe)?;
            self.is_text = entry.format == FileFormat::Text;
            file = Some(opened);
        }
        (self.file, self.blocks, self.is_damaged) = (file, contents.blocks, contents.is_damaged);
        (self.current, self.next) = (index, 0);
        Ok(())
    }

    /// Returns the next block. It is `None` if the next item is a tape mark.
    fn peek(&self) -> Result<Option<Extent>, TapeError> {
        match self.blocks.get(self.next) {
            None if self.is_damaged => Err(TapeError::Incomplete),
            block => Ok(block.copied()),
        }
    }

    /// Moves to the position after the next item.
    ///
    /// - `block`: the next block, or `None` for a tape mark.
    fn pass(&mut self, block: Option<Extent>) -> Result<Item, TapeError> {
        if block.is_some() {
            self.next += 1;
            return Ok(Item::Block);
        }
        // The tape has an unlimited number of tape marks at its end.
        if self.current < self.entries.len() {
            self.enter(self.current + 1)?;
        }
        Ok(Item::Mark)
    }
}

impl TapeImage for OpticalTape {
    fn format(&self) -> &'static str {
        "OMA"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn position(&self) -> u64 {
        self.blocks.get(self.next).map_or(0, |block| block.offset)
    }

    fn rewind(&mut self) {
        // If the first file is not available anymore, the next command reports the error.
        if self.enter(0).is_err() {
            (self.current, self.next, self.is_damaged) = (0, 0, true);
            self.blocks.clear();
        }
    }

    fn read(&mut self, block: &mut Vec<u8>) -> Result<Item, TapeError> {
        block.clear();
        let next = self.peek()?;
        if let (Some(extent), Some(file)) = (next, &self.file) {
            block.resize(extent.length as usize, 0);
            read_at(file, block, extent.offset)?;
            if self.is_text {
                block.retain(|&character| character != b'\r');
                self.page.encode(block);
            }
        }
        self.pass(next)
    }

    fn forward(&mut self) -> Result<Item, TapeError> {
        let next = self.peek()?;
        self.pass(next)
    }

    fn backward(&mut self) -> Result<Item, TapeError> {
        if self.next > 0 {
            self.next -= 1;
            return Ok(Item::Block);
        }
        let before = self.current.checked_sub(1).ok_or(TapeError::AtStart)?;
        self.enter(before)?;
        self.next = self.blocks.len();
        Ok(Item::Mark)
    }

    fn write(&mut self, _: Item, _: &[u8]) -> Result<(), TapeError> {
        Err(TapeError::ReadOnly)
    }

    fn erase(&mut self) -> Result<(), TapeError> {
        Err(TapeError::ReadOnly)
    }

    fn synchronize(&mut self) -> Result<(), TapeError> {
        Ok(())
    }
}

/// Reads the description of a tape. The error is a text for the operator.
///
/// - `text`: the contents of the file.
/// - `folder`: the folder of the description. The names of the files are relative to it.
fn read_description(text: &str, folder: &Path) -> Result<Entries, String> {
    let mut lines = (1..).zip(text.lines());
    if !lines.next().is_some_and(|(_, line)| line.starts_with("@TDF")) {
        return Err("the first line of the description is not @TDF".to_owned());
    }
    let mut entries = Vec::new();
    for (number, line) in lines {
        let line = line.trim();
        if line.eq_ignore_ascii_case("EOT") {
            break;
        }
        entries.push(if line.eq_ignore_ascii_case("TM") {
            None
        } else {
            let entry = read_entry(line, folder);
            Some(entry.map_err(|reason| format!("line {number}: {reason}"))?)
        });
    }
    if entries.is_empty() {
        return Err("the description has no files".to_owned());
    }
    Ok(entries)
}

/// Reads the line of a file. The error is a text for the operator.
///
/// - `line`: the line.
/// - `folder`: the folder of the description.
fn read_entry(line: &str, folder: &Path) -> Result<Entry, String> {
    // A name that contains blanks is between quotation marks.
    let (name, rest) = match line.strip_prefix('"') {
        Some(line) => line.split_once('"'),
        None => line.split_once(char::is_whitespace),
    }
    .ok_or("the format of the file is missing")?;
    let words: Vec<String> = rest.split_whitespace().map(str::to_ascii_uppercase).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let format = match words[..] {
        ["HEADERS", ..] => FileFormat::Headers,
        ["TEXT", ..] => FileFormat::Text,
        ["FIXED" | "UNDEFINED", "RECSIZE", size, ..] => match size.parse::<u16>() {
            Ok(size) if size > 0 => FileFormat::Fixed(size.into()),
            _ => return Err(format!("the block size {size:?} is not correct")),
        },
        ["FIXED" | "UNDEFINED", ..] => return Err("the word RECSIZE is missing".to_owned()),
        [] => return Err("the format of the file is missing".to_owned()),
        [format, ..] => return Err(format!("the format {format:?} is not known")),
    };
    Ok(Entry { path: folder.join(name.replace('\\', "/")), format })
}

/// The contents of a file on the tape.
#[derive(Debug, Default)]
struct Contents {
    blocks: Vec<Extent>,
    /// The file has an error after the last block.
    is_damaged: bool,
}

/// Finds the blocks of a file.
///
/// - `file`: the file.
/// - `format`: its format.
fn find_blocks(file: &File, format: FileFormat) -> io::Result<Contents> {
    let size = file.metadata()?.len();
    match format {
        FileFormat::Headers => find_headers(file, size),
        FileFormat::Text => find_lines(BufReader::new(file)),
        FileFormat::Fixed(length) => {
            let block = |offset| {
                let length = u64::from(length).min(size - offset) as u32;
                Extent { offset, length }
            };
            let blocks = (0..size).step_by(length as usize).map(block).collect();
            Ok(Contents { blocks, is_damaged: false })
        }
    }
}

/// Finds the blocks of a file that has headers.
///
/// - `file`: the file.
/// - `size`: the number of bytes in the file.
fn find_headers(file: &File, size: u64) -> io::Result<Contents> {
    let (mut contents, mut position) = (Contents::default(), 0);
    while position < size {
        let mut header = [0; HEADER as usize];
        if position + HEADER > size {
            contents.is_damaged = true;
            break;
        }
        read_at(file, &mut header, position)?;
        let [l0, l1, l2, l3, _, _, _, _, identifier @ .., _, _, _, _] = header;
        let length = u32::from_le_bytes([l0, l1, l2, l3]);
        if length == MARK && identifier == IDENTIFIER {
            break;
        }
        let offset = position + HEADER;
        if identifier != IDENTIFIER
            || !(1..=LONGEST_BLOCK as u32).contains(&length)
            || offset + u64::from(length) > size
        {
            contents.is_damaged = true;
            break;
        }
        contents.blocks.push(Extent { offset, length });
        // The next header starts at a position that is a multiple of 16.
        position = offset + u64::from(length).next_multiple_of(HEADER);
    }
    Ok(contents)
}

/// Finds the lines of a text file.
///
/// - `text`: the file.
fn find_lines(mut text: impl BufRead) -> io::Result<Contents> {
    let (mut contents, mut line, mut offset) = (Contents::default(), Vec::new(), 0);
    loop {
        line.clear();
        let count = text.read_until(b'\n', &mut line)?;
        let end = line.iter().position(|&character| character == END_OF_TEXT);
        let data = &line[..end.unwrap_or(count)];
        if data.is_empty() {
            return Ok(contents);
        }
        let length = data.strip_suffix(b"\n").unwrap_or(data).len();
        // A block cannot be empty, and the last line must be complete.
        let is_empty = data[..length].iter().all(|&character| character == b'\r');
        if is_empty || length == data.len() || length > LONGEST_BLOCK {
            contents.is_damaged = true;
            return Ok(contents);
        }
        contents.blocks.push(Extent { offset, length: length as u32 });
        offset += count as u64;
    }
}
