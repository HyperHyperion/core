// SPDX-License-Identifier: QPL-1.0
// DASDSEQ.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright James M. Morrison, 2001-2010
// Changes and additions Copyright 2001-2009, James M. Morrison
// Translated to Rust from dasdseq.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The records in the blocks of a data set.

use std::io;

use crate::{Dataset, RecordFormat, RecordKind, half, invalid};

/// The number of bytes in the length field of a block or of a record.
const LENGTH_FIELD: usize = 4;

/// Finds the records in the blocks of a data set or of a member.
#[derive(Debug)]
pub struct RecordReader {
    format: RecordFormat,
    record_length: usize,
    /// The first parts of a record that continues in the next block.
    parts: Option<Vec<u8>>,
}

impl RecordReader {
    /// Makes a reader.
    ///
    /// - `dataset`: the data set.
    pub fn new(dataset: &Dataset) -> Self {
        Self::with_format(dataset.format, dataset.record_length.into())
    }

    /// Makes a reader for data without a label of a disk.
    ///
    /// - `format`: the format of the records.
    /// - `record_length`: the number of bytes in a record of fixed length.
    pub fn with_format(format: RecordFormat, record_length: usize) -> Self {
        Self { format, record_length, parts: None }
    }

    /// Gives each record of a block to a function. The records do not contain their length fields.
    ///
    /// - `block`: the data of the block.
    /// - `take`: the function.
    pub fn read(
        &mut self,
        block: &[u8],
        take: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        match self.format.kind() {
            RecordKind::Fixed if self.record_length != 0 => {
                if !block.len().is_multiple_of(self.record_length) {
                    return Err(invalid(format!(
                        "a block of {} bytes does not contain records of {} bytes",
                        block.len(),
                        self.record_length
                    )));
                }
                block.chunks_exact(self.record_length).try_for_each(take)
            }
            RecordKind::Variable => self.read_variable(block, take),
            RecordKind::Fixed | RecordKind::Undefined => take(block),
        }
    }

    /// Does the function of [`RecordReader::read`] for records of variable length.
    ///
    /// - `block`, `take`: see [`RecordReader::read`].
    fn read_variable(
        &mut self,
        block: &[u8],
        take: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let damaged = || invalid("the length of a variable record is not correct");
        let length = |bytes: &[u8]| (bytes.len() >= LENGTH_FIELD).then(|| half(bytes, 0).into());
        let end = match *block {
            // A long block of a tape has a length with four bytes.
            [high, b, c, d, ..] if high & 0x80 != 0 => {
                u32::from_be_bytes([high & 0x7F, b, c, d]) as usize
            }
            _ => length(block).ok_or_else(damaged)?,
        };
        let mut rest = block.get(LENGTH_FIELD..end).ok_or_else(damaged)?;
        while !rest.is_empty() {
            let end: usize = length(rest).ok_or_else(damaged)?;
            let record = rest.get(LENGTH_FIELD..end).ok_or_else(damaged)?;
            // The position of this part in its record: the two bits tell if there are parts
            // before it, and after it.
            let position = if self.format.is_spanned() { rest[2] & 0x03 } else { 0 };
            rest = &rest[end..];
            let (has_next, has_last) = (matches!(position, 1 | 3), matches!(position, 2 | 3));
            if has_last != self.parts.is_some() {
                return Err(invalid("a part of a record is missing"));
            }
            if !has_last && !has_next {
                take(record)?;
                continue;
            }
            let mut parts = self.parts.take().unwrap_or_default();
            parts.extend_from_slice(record);
            if has_next {
                self.parts = Some(parts);
            } else {
                take(&parts)?;
            }
        }
        Ok(())
    }
}
