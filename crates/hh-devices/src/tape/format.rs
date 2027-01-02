// SPDX-License-Identifier: QPL-1.0
// AWSTAPE.C    (C) Copyright Roger Bowler, 1999-2012
// HETLIB.C    (C) Copyright Leland Lucius, 2000-2012
//             (C) and others 2013-2023
// HETLIB.C     (C) Copyright Leland Lucius, 2000-2009
// FAKETAPE.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from awstape.c, hetlib.c and faketape.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The headers of the blocks in a tape file.

use super::{Compression, LONGEST_CHUNK, TapeError};

/// The number of bytes in the longest header.
pub(super) const LONGEST_HEADER: usize = 12;

/// A part of a block. A long block can have more than one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Chunk {
    /// The number of data bytes in the part before this one.
    pub(super) previous: u16,
    /// The number of data bytes in this part.
    pub(super) length: u16,
    pub(super) is_mark: bool,
    /// This is the first part of the block.
    pub(super) is_first: bool,
    /// This is the last part of the block.
    pub(super) is_last: bool,
    /// The method that made the block smaller.
    pub(super) method: Compression,
}

/// The format of the headers.
pub(super) trait ChunkFormat: Send {
    /// The number of bytes in a header.
    const HEADER: usize;
    /// A block can have more than one part.
    const HAS_PARTS: bool;

    /// Reads a header.
    ///
    /// - `header`: the bytes.
    fn decode(header: &[u8]) -> Result<Chunk, TapeError>;

    /// Writes a header.
    ///
    /// - `chunk`: the contents of the header.
    /// - `output`: the header goes to the end of this buffer.
    fn encode(chunk: &Chunk, output: &mut Vec<u8>);
}

/// The first byte of flags: the first part of a block.
const FIRST: u8 = 0x80;
/// The first byte of flags: a tape mark.
const MARK: u8 = 0x40;
/// The first byte of flags: the last part of a block.
const LAST: u8 = 0x20;
/// The first byte of flags: the code of the compression method.
const METHOD: u8 = 0x03;
/// The second byte of flags: the zlib method, as the products of Bus-Tech write it.
const ALTERNATE_ZLIB: u8 = 0x80;

/// The format of the files with the extension `aws`. The files with the extension `het` have the
/// same format, but their blocks are compressed.
pub(super) struct Awstape;

impl ChunkFormat for Awstape {
    const HEADER: usize = 6;
    const HAS_PARTS: bool = true;

    fn decode(header: &[u8]) -> Result<Chunk, TapeError> {
        let &[l0, l1, p0, p1, first, second] = header else { return Err(TapeError::Incomplete) };
        let method = match (first & METHOD, second & ALTERNATE_ZLIB != 0) {
            (0, true) => Compression::Zlib,
            (_, true) => return Err(TapeError::UnknownMethod),
            (code, false) => Compression::from_code(code).ok_or(TapeError::UnknownMethod)?,
        };
        Ok(Chunk {
            previous: u16::from_le_bytes([p0, p1]),
            length: u16::from_le_bytes([l0, l1]),
            is_mark: first & MARK != 0,
            is_first: first & FIRST != 0,
            is_last: first & LAST != 0,
            method,
        })
    }

    fn encode(chunk: &Chunk, output: &mut Vec<u8>) {
        let flags = if chunk.is_mark {
            MARK
        } else {
            (u8::from(chunk.is_first) * FIRST)
                | (u8::from(chunk.is_last) * LAST)
                | chunk.method.code()
        };
        output.extend(chunk.length.to_le_bytes());
        output.extend(chunk.previous.to_le_bytes());
        output.extend([flags, 0]);
    }
}

/// Returns the compression that the flags of the first header show. It is `None` if the header is
/// a tape mark, because such a header does not show the format.
///
/// - `first`: the first byte of flags.
/// - `second`: the second byte of flags.
pub(super) fn is_compressed(first: u8, second: u8) -> Option<bool> {
    (first & MARK == 0).then_some(first & METHOD != 0 || second & ALTERNATE_ZLIB != 0)
}

/// The format of the files that the system FLEX-ES writes. A header has three numbers in
/// hexadecimal characters: the previous length, the length, and the exclusive or of the two.
pub(super) struct FakeTape;

impl ChunkFormat for FakeTape {
    const HEADER: usize = 12;
    const HAS_PARTS: bool = false;

    fn decode(header: &[u8]) -> Result<Chunk, TapeError> {
        let number = |position: usize| {
            let digits = header.get(position..position + 4).ok_or(TapeError::Incomplete)?;
            let digits = str::from_utf8(digits).map_err(|_| TapeError::Damaged)?;
            u16::from_str_radix(digits, 16).map_err(|_| TapeError::Damaged)
        };
        let (previous, length, check) = (number(0)?, number(4)?, number(8)?);
        if previous ^ length != check {
            return Err(TapeError::Damaged);
        }
        Ok(Chunk {
            previous,
            length,
            is_mark: length == 0,
            is_first: true,
            is_last: true,
            method: Compression::None,
        })
    }

    fn encode(chunk: &Chunk, output: &mut Vec<u8>) {
        let (previous, length) = (chunk.previous, chunk.length);
        let text = format!("{previous:04X}{length:04X}{:04X}", previous ^ length);
        output.extend(text.into_bytes());
    }
}

const _: () = assert!(LONGEST_CHUNK == u16::MAX as usize);
