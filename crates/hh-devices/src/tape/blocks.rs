// SPDX-License-Identifier: QPL-1.0
// AWSTAPE.C    (C) Copyright Roger Bowler, 1999-2012
// HETLIB.C    (C) Copyright Leland Lucius, 2000-2012
//             (C) and others 2013-2023
// HETLIB.C     (C) Copyright Leland Lucius, 2000-2009
// FAKETAPE.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from awstape.c, hetlib.c and faketape.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A tape file that has a header before each block.
//!
//! Each header contains the length of its data and the length of the data before it. Thus the
//! tape can move in the two directions, and needs no table.

use std::fs::File;
use std::io;
use std::marker::PhantomData;

use hh_host::file::{read_at, write_at};

use super::format::{Chunk, ChunkFormat, LONGEST_HEADER};
use super::{Compression, Item, LONGEST_BLOCK, LONGEST_CHUNK, TapeError, TapeImage};

/// The first size of the buffer for a block that is not compressed anymore. Most blocks fit.
const USUAL_BLOCK: usize = 0x1_0000;

/// How to write a block.
#[derive(Clone, Copy, Debug)]
pub(super) struct BlockOptions {
    pub(super) compression: Compression,
    pub(super) level: u32,
    pub(super) chunk_size: usize,
}

/// A place in the file between two parts.
#[derive(Clone, Copy, Default)]
struct Place {
    position: u64,
    /// The number of data bytes in the part before this place.
    previous: u16,
}

/// A tape file that has a header before each block.
pub(super) struct Blocks<F> {
    name: &'static str,
    file: File,
    /// The number of bytes in the file.
    size: u64,
    is_read_only: bool,
    options: BlockOptions,
    place: Place,
    /// The host can have data that are not on its disk.
    is_changed: bool,
    /// The compressed data of a block.
    small: Vec<u8>,
    /// The bytes to write.
    output: Vec<u8>,
    format: PhantomData<F>,
}

impl<F: ChunkFormat> Blocks<F> {
    /// Makes a tape from a file.
    ///
    /// - `name`: the name of the format.
    /// - `file`: the file.
    /// - `is_read_only`: the program cannot write.
    /// - `options`: how to write a block.
    pub(super) fn new(
        name: &'static str,
        file: File,
        is_read_only: bool,
        options: BlockOptions,
    ) -> io::Result<Self> {
        let size = file.metadata()?.len();
        Ok(Self {
            name,
            file,
            size,
            is_read_only,
            options,
            place: Place::default(),
            is_changed: false,
            small: Vec::new(),
            output: Vec::new(),
            format: PhantomData,
        })
    }

    /// Reads a header.
    ///
    /// - `position`: the position of the header.
    fn chunk(&self, position: u64) -> Result<Chunk, TapeError> {
        if position == self.size {
            return Err(TapeError::Empty);
        }
        let mut header = [0; LONGEST_HEADER];
        let header = &mut header[..F::HEADER];
        read_at(&self.file, header, position)?;
        F::decode(header)
    }

    /// Returns the place after a part.
    ///
    /// - `place`: the place before the part.
    /// - `chunk`: the header of the part.
    fn after(place: Place, chunk: &Chunk) -> Place {
        let length = F::HEADER as u64 + u64::from(chunk.length);
        Place { position: place.position + length, previous: chunk.length }
    }

    /// Calls a function for each part of the next block, and returns the place after the block.
    ///
    /// - `function`: the function. Its arguments are the position of the data and the header.
    fn walk(
        &self,
        mut function: impl FnMut(u64, &Chunk) -> Result<(), TapeError>,
    ) -> Result<(Place, Item), TapeError> {
        let (mut place, mut length, mut is_start) = (self.place, 0, true);
        loop {
            let chunk = self.chunk(place.position)?;
            let data = place.position + F::HEADER as u64;
            place = Self::after(place, &chunk);
            length += usize::from(chunk.length);
            if chunk.is_mark && length == 0 {
                return Ok((place, Item::Mark));
            }
            // A tape mark or the start of a different block cannot be in the middle of a block.
            if chunk.is_mark || (chunk.is_first && !is_start) || length > LONGEST_BLOCK {
                return Err(TapeError::Damaged);
            }
            if place.position > self.size {
                return Err(TapeError::Incomplete);
            }
            function(data, &chunk)?;
            if chunk.is_last {
                // A block without data is a tape mark for the program.
                return Ok((place, if length == 0 { Item::Mark } else { Item::Block }));
            }
            is_start = false;
        }
    }

    /// Writes bytes at the current place. The file ends after them.
    ///
    /// - `bytes`: the bytes.
    fn write_end(&mut self, bytes: &[u8]) -> Result<(), TapeError> {
        let position = self.place.position;
        self.is_changed = true;
        write_at(&self.file, bytes, position)?;
        let end = position + bytes.len() as u64;
        if self.size > end {
            self.file.set_len(end)?;
        }
        self.size = end;
        Ok(())
    }

    /// Returns an error if the program cannot write.
    fn must_be_writable(&self) -> Result<(), TapeError> {
        if self.is_read_only { Err(TapeError::ReadOnly) } else { Ok(()) }
    }
}

impl<F: ChunkFormat> TapeImage for Blocks<F> {
    fn format(&self) -> &'static str {
        self.name
    }

    fn is_read_only(&self) -> bool {
        self.is_read_only
    }

    fn position(&self) -> u64 {
        self.place.position
    }

    fn rewind(&mut self) {
        self.place = Place::default();
    }

    fn read(&mut self, block: &mut Vec<u8>) -> Result<Item, TapeError> {
        block.clear();
        let mut method = None;
        let mut small = std::mem::take(&mut self.small);
        small.clear();
        let result = self.walk(|position, chunk| {
            if *method.get_or_insert(chunk.method) != chunk.method {
                return Err(TapeError::Damaged);
            }
            let target = if chunk.method == Compression::None { &mut *block } else { &mut small };
            let old = target.len();
            target.resize(old + usize::from(chunk.length), 0);
            Ok(read_at(&self.file, &mut target[old..], position)?)
        });
        self.small = small;
        let (place, item) = result?;
        if let Some(method) = method.filter(|method| *method != Compression::None) {
            let expand = |size| {
                block.resize(size, 0);
                method.expand(&self.small, block)
            };
            let length = [USUAL_BLOCK, LONGEST_BLOCK].into_iter().find_map(expand);
            block.truncate(length.ok_or(TapeError::Damaged)?);
        }
        self.place = place;
        Ok(item)
    }

    fn forward(&mut self) -> Result<Item, TapeError> {
        let (place, item) = self.walk(|_, _| Ok(()))?;
        self.place = place;
        Ok(item)
    }

    fn backward(&mut self) -> Result<Item, TapeError> {
        let (mut place, mut length) = (self.place, 0);
        if place.position == 0 {
            return Err(TapeError::AtStart);
        }
        loop {
            let distance = F::HEADER as u64 + u64::from(place.previous);
            let position = place.position.checked_sub(distance).ok_or(TapeError::Damaged)?;
            let chunk = self.chunk(position)?;
            if chunk.length != place.previous {
                return Err(TapeError::Damaged);
            }
            place = Place { position, previous: chunk.previous };
            length += usize::from(chunk.length);
            if chunk.is_mark || chunk.is_first || position == 0 {
                self.place = place;
                return Ok(if length == 0 { Item::Mark } else { Item::Block });
            }
        }
    }

    fn write(&mut self, item: Item, data: &[u8]) -> Result<(), TapeError> {
        self.must_be_writable()?;
        let limit = if F::HAS_PARTS { LONGEST_BLOCK } else { LONGEST_CHUNK };
        if data.len() > limit {
            return Err(TapeError::TooLong);
        }
        let BlockOptions { compression, level, chunk_size } = self.options;
        let (mut method, mut content) = (Compression::None, data);
        if F::HAS_PARTS && compression != Compression::None && !data.is_empty() {
            // The result must be smaller than the block.
            self.small.resize(data.len() - 1, 0);
            if let Some(length) = compression.compress(data, &mut self.small, Some(level)) {
                (method, content) = (compression, &self.small[..length]);
            }
        }
        let chunk_size = if F::HAS_PARTS { chunk_size } else { LONGEST_CHUNK };
        let count = content.len().div_ceil(chunk_size).max(1);
        let mut output = std::mem::take(&mut self.output);
        output.clear();
        let mut previous = self.place.previous;
        for index in 0..count {
            let start = index * chunk_size;
            let part = &content[start..content.len().min(start + chunk_size)];
            let length = part.len() as u16;
            let chunk = Chunk {
                previous,
                length,
                is_mark: item == Item::Mark,
                is_first: index == 0,
                is_last: index + 1 == count,
                method,
            };
            F::encode(&chunk, &mut output);
            output.extend_from_slice(part);
            previous = length;
        }
        let result = self.write_end(&output);
        let length = output.len() as u64;
        self.output = output;
        result?;
        self.place = Place { position: self.place.position + length, previous };
        Ok(())
    }

    fn erase(&mut self) -> Result<(), TapeError> {
        self.must_be_writable()?;
        self.write_end(&[])
    }

    fn synchronize(&mut self) -> Result<(), TapeError> {
        if std::mem::take(&mut self.is_changed) {
            self.file.sync_data()?;
        }
        Ok(())
    }
}
