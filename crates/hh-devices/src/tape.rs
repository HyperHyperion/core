// SPDX-License-Identifier: QPL-1.0
// TAPEDEV.C    (C) Copyright Roger Bowler, 1999-2012
// AWSTAPE.C    (C) Copyright Roger Bowler, 1999-2012
// HETTAPE.C    (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from tapedev.c, awstape.c and hettape.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The magnetic tapes.
//!
//! [`open`] finds the format of a tape file and returns a [`TapeImage`], which reads and writes
//! blocks and tape marks. A [`Tape`] adds the functions that do not depend on the format: it
//! counts the blocks and the files, finds a block by its number, and knows the end of the tape.

mod blocks;
mod format;
mod optical;

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use hh_text::CodePage;

pub use crate::compression::Compression;
use blocks::{BlockOptions, Blocks};
use format::{Awstape, FakeTape};
use optical::OpticalTape;

/// The largest number of bytes in a block.
pub const LONGEST_BLOCK: usize = 0x20_0000;
/// The numbers of bytes that a part of a block can have.
pub const CHUNK_SIZES: std::ops::RangeInclusive<usize> = 4096..=LONGEST_CHUNK;
/// The largest number of bytes in a part of a block.
const LONGEST_CHUNK: usize = 0xFFFF;

/// What a tape has at a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A block of data.
    Block,
    /// A tape mark, which is the end of a file.
    Mark,
}

/// The reason why a tape did not do a function.
#[derive(Debug)]
pub enum TapeError {
    /// The tape is at its start, and cannot move back.
    AtStart,
    /// The tape has no data after this position.
    Empty,
    /// The file ends in the middle of a block.
    Incomplete,
    /// The data of the file are not correct.
    Damaged,
    /// The compression method is not known.
    UnknownMethod,
    /// The block has too many bytes for the format.
    TooLong,
    /// The tape has no space for more data.
    Full,
    /// The program cannot write to this tape.
    ReadOnly,
    /// The host reported an error.
    Host(io::Error),
}

impl fmt::Display for TapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AtStart => "the tape is at its start",
            Self::Empty => "the tape has no data after this position",
            Self::Incomplete => "the file ends in the middle of a block",
            Self::Damaged => "the data of the tape are not correct",
            Self::UnknownMethod => "the compression method is not known",
            Self::TooLong => "the block is too long",
            Self::Full => "the tape is full",
            Self::ReadOnly => "the tape is read-only",
            Self::Host(error) => return write!(f, "the host reported an error: {error}"),
        })
    }
}

impl std::error::Error for TapeError {}

impl From<io::Error> for TapeError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::Full,
            io::ErrorKind::UnexpectedEof => Self::Incomplete,
            _ => Self::Host(error),
        }
    }
}

impl From<TapeError> for io::Error {
    fn from(error: TapeError) -> Self {
        match error {
            TapeError::Host(error) => error,
            TapeError::Incomplete | TapeError::Damaged | TapeError::UnknownMethod => {
                Self::new(io::ErrorKind::InvalidData, error)
            }
            _ => Self::other(error),
        }
    }
}

/// The place where the host keeps a tape. Each format of a tape file implements this trait.
///
/// The position of a tape is always between two items. If a function returns an error, the
/// position stays the same.
pub trait TapeImage: Send {
    /// Returns the name of the format.
    fn format(&self) -> &'static str;

    /// Returns true if the program cannot write.
    fn is_read_only(&self) -> bool;

    /// Returns the position in the file.
    fn position(&self) -> u64;

    /// Moves to the start of the tape.
    fn rewind(&mut self);

    /// Reads the next item.
    ///
    /// - `block`: the buffer. The function replaces its contents with the data of the block.
    fn read(&mut self, block: &mut Vec<u8>) -> Result<Item, TapeError>;

    /// Moves to the position after the next item.
    fn forward(&mut self) -> Result<Item, TapeError>;

    /// Moves to the position before the item that is before the current position.
    fn backward(&mut self) -> Result<Item, TapeError>;

    /// Writes an item. The tape then has no data after it.
    ///
    /// - `item`: the type of the item.
    /// - `data`: the data of a block. A tape mark has no data.
    fn write(&mut self, item: Item, data: &[u8]) -> Result<(), TapeError>;

    /// Removes all data after the current position.
    fn erase(&mut self) -> Result<(), TapeError>;

    /// Waits until the host has all data on its disk.
    fn synchronize(&mut self) -> Result<(), TapeError>;
}

/// The properties of a tape file that the operator selects.
#[derive(Clone, Debug)]
pub struct ImageOptions {
    /// The program cannot write.
    pub is_read_only: bool,
    /// The compression method for new blocks. If it is `None`, the format selects the method.
    pub compression: Option<Compression>,
    /// The level of the compression, from 1 to 9.
    pub level: u32,
    /// The largest number of bytes in a part of a block. See [`CHUNK_SIZES`].
    pub chunk_size: usize,
    /// The character sets of the host and of the guest. A format with text lines uses them.
    pub page: &'static CodePage,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            is_read_only: false,
            compression: None,
            level: 4,
            chunk_size: LONGEST_CHUNK,
            page: <&CodePage>::default(),
        }
    }
}

/// The formats of a tape file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Awstape,
    /// The same as [`Format::Awstape`], but the blocks can be compressed.
    Het,
    FakeTape,
    Optical,
}

impl Format {
    /// Returns the format for the start of a file. It is `None` if the data do not show the
    /// format.
    ///
    /// - `start`: the first bytes of the file.
    fn of_data(start: &[u8]) -> Option<Self> {
        match *start {
            [b'@', b'T', b'D', b'F', ..] => Some(Self::Optical),
            [b'0', b'0', b'0', b'0', _, _, ..] => Some(Self::FakeTape),
            [_, _, 0, 0, first, second, ..] => {
                let is_compressed = format::is_compressed(first, second)?;
                Some(if is_compressed { Self::Het } else { Self::Awstape })
            }
            _ => None,
        }
    }

    /// Returns the format for the name of a file.
    ///
    /// - `path`: the name.
    fn of_name(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "aws" => Some(Self::Awstape),
            "het" => Some(Self::Het),
            "fkt" => Some(Self::FakeTape),
            "tdf" => Some(Self::Optical),
            _ => None,
        }
    }
}

/// Opens the file of a tape. The start of the file shows its format. If it does not, the name of
/// the file selects the format. If the file does not exist, this function makes a tape that has
/// only two tape marks.
///
/// - `path`: the name of the file.
/// - `options`: the properties that the operator selects.
pub fn open(path: &Path, options: &ImageOptions) -> io::Result<Box<dyn TapeImage>> {
    let by_name = Format::of_name(path);
    // The program can only read a tape on an optical disc. Thus do not make its file.
    let is_read_only = options.is_read_only || by_name == Some(Format::Optical);
    let (mut file, is_read_only) = open_file(path, is_read_only)?;
    let mut start = Vec::new();
    Read::by_ref(&mut file).take(6).read_to_end(&mut start)?;
    let format = match (Format::of_data(&start), by_name) {
        // The first block of a compressed tape is often not compressed, because it is short.
        (Some(Format::Awstape), Some(Format::Het)) => Format::Het,
        (Some(format), _) | (None, Some(format)) => format,
        (None, None) => Format::Awstape,
    };
    let compression = options.compression.unwrap_or(match format {
        Format::Het => Compression::Zlib,
        _ => Compression::None,
    });
    let ImageOptions { level, chunk_size, .. } = *options;
    let block_options = BlockOptions { compression, level, chunk_size };
    let mut image: Box<dyn TapeImage> = match format {
        Format::Awstape => {
            Box::new(Blocks::<Awstape>::new("AWS", file, is_read_only, block_options)?)
        }
        Format::Het => Box::new(Blocks::<Awstape>::new("HET", file, is_read_only, block_options)?),
        Format::FakeTape => {
            Box::new(Blocks::<FakeTape>::new("FakeTape", file, is_read_only, block_options)?)
        }
        Format::Optical => Box::new(OpticalTape::open(path, file, options.page)?),
    };
    if start.is_empty() && !is_read_only {
        for _ in 0..2 {
            image.write(Item::Mark, &[])?;
        }
        image.rewind();
    }
    Ok(image)
}

/// Opens a file, and makes it if it does not exist. The result also tells if the file is
/// read-only.
///
/// - `path`: the name of the file.
/// - `is_read_only`: the operator does not permit the program to write.
fn open_file(path: &Path, is_read_only: bool) -> io::Result<(File, bool)> {
    if !is_read_only {
        let file =
            OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path);
        match file {
            Ok(file) => return Ok((file, false)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) => {}
            Err(error) => return Err(error),
        }
    }
    File::open(path).map(|file| (file, true))
}

/// The length of a tape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TapeLength {
    /// The largest size of the file. If it is zero, the tape has no end.
    pub longest: u64,
    /// The program gets a warning if the tape has less space than this.
    pub margin: u64,
    /// The program gets an error if a block does not fit. If this is false, the program gets only
    /// the warning.
    pub is_strict: bool,
}

/// A tape.
pub struct Tape {
    image: Box<dyn TapeImage>,
    length: TapeLength,
    /// The number of items before the current position.
    block: u32,
    /// The number of tape marks before the current position.
    marks: u32,
}

impl Tape {
    /// Makes a tape. Its position is the start.
    ///
    /// - `image`: the tape file.
    /// - `length`: the length of the tape.
    pub fn new(mut image: Box<dyn TapeImage>, length: TapeLength) -> Self {
        image.rewind();
        Self { image, length, block: 0, marks: 0 }
    }

    /// Returns the tape file.
    pub fn image(&self) -> &dyn TapeImage {
        &*self.image
    }

    /// Returns the number of the block after the current position. The first block has the number
    /// zero. Tape marks also have a number.
    pub fn block(&self) -> u32 {
        self.block
    }

    /// Returns the number of the file at the current position. The first file has the number one.
    pub fn file(&self) -> u32 {
        self.marks + 1
    }

    /// Returns true if the tape is at its start.
    pub fn is_at_start(&self) -> bool {
        self.block == 0
    }

    /// Returns true if the tape is near its end.
    pub fn is_near_end(&self) -> bool {
        let position = self.image.position();
        self.length.longest != 0
            && position != 0
            && position.saturating_add(self.length.margin) > self.length.longest
    }

    /// Moves to the start of the tape.
    pub fn rewind(&mut self) {
        self.image.rewind();
        (self.block, self.marks) = (0, 0);
    }

    /// Reads the next item.
    ///
    /// - `block`: see [`TapeImage::read`].
    pub fn read(&mut self, block: &mut Vec<u8>) -> Result<Item, TapeError> {
        let item = self.image.read(block)?;
        Ok(self.passed(item))
    }

    /// Reads the item before the current position, and moves to the position before it.
    ///
    /// - `block`: see [`TapeImage::read`].
    pub fn read_backward(&mut self, block: &mut Vec<u8>) -> Result<Item, TapeError> {
        if self.backward()? == Item::Mark {
            return Ok(Item::Mark);
        }
        self.read(block)?;
        self.backward()
    }

    /// Moves to the position after the next item.
    pub fn forward(&mut self) -> Result<Item, TapeError> {
        let item = self.image.forward()?;
        Ok(self.passed(item))
    }

    /// Moves to the position before the item that is before the current position.
    pub fn backward(&mut self) -> Result<Item, TapeError> {
        let item = self.image.backward()?;
        self.block = self.block.saturating_sub(1);
        self.marks = self.marks.saturating_sub((item == Item::Mark).into());
        Ok(item)
    }

    /// Moves to the position after the next tape mark.
    pub fn forward_file(&mut self) -> Result<(), TapeError> {
        while self.forward()? == Item::Block {}
        Ok(())
    }

    /// Moves to the position before the tape mark that is before the current position.
    pub fn backward_file(&mut self) -> Result<(), TapeError> {
        while self.backward()? == Item::Block {}
        Ok(())
    }

    /// Moves to the position before a block.
    ///
    /// - `block`: the number of the block. See [`Tape::block`].
    pub fn locate(&mut self, block: u32) -> Result<(), TapeError> {
        // The start of the tape can be nearer than the current position.
        if block < self.block / 2 {
            self.rewind();
        }
        while self.block > block {
            self.backward()?;
        }
        while self.block < block {
            self.forward()?;
        }
        Ok(())
    }

    /// Writes an item.
    ///
    /// - `item`: the type of the item.
    /// - `data`: see [`TapeImage::write`].
    pub fn write(&mut self, item: Item, data: &[u8]) -> Result<(), TapeError> {
        let end = self.image.position() + data.len() as u64;
        if self.length.is_strict && self.length.longest != 0 && end > self.length.longest {
            return Err(TapeError::Full);
        }
        self.image.write(item, data)?;
        self.passed(item);
        Ok(())
    }

    /// Removes all data after the current position.
    pub fn erase(&mut self) -> Result<(), TapeError> {
        self.image.erase()
    }

    /// Waits until the host has all data on its disk.
    pub fn synchronize(&mut self) -> Result<(), TapeError> {
        self.image.synchronize()
    }

    /// Counts an item that the tape moved forward over, and returns it.
    ///
    /// - `item`: the type of the item.
    fn passed(&mut self, item: Item) -> Item {
        self.block += 1;
        self.marks += u32::from(item == Item::Mark);
        item
    }
}

#[cfg(test)]
mod tests;
