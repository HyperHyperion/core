// SPDX-License-Identifier: QPL-1.0
// DASDLOAD2.H  (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Additional credits:
//      Corrections to CVOL initialization logic by Jay Maynard
//      IEBCOPY native dataset support by Ronen Tzur
//      Standardized Messages by P. Gorlinsky
// Translated to Rust from dasdload2.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The files that contain a partitioned data set.
//!
//! The program IEBCOPY writes ("unloads") a partitioned data set to a file. The file has two
//! records with a description, and then all blocks of the data set with their addresses. The
//! command TRANSMIT of TSO puts such a file into a second format, which can go through a network.

use std::io;

use crate::dataset::{Extent, Organization};
use crate::layout::Attributes;
use crate::{Position, half, invalid};

/// The number of bytes in the record with the description. Some programs omit the last four.
const DESCRIPTION_LENGTH: usize = 56;
/// The number of bytes in the record with the extents.
const EXTENTS_LENGTH: usize = 276;
/// The number of bytes before the key of a block.
const BLOCK_HEADER: usize = 12;
/// The number of bytes in the key and the data of a block of the directory.
const DIRECTORY_BLOCK: usize = 264;

/// A block of the data set.
pub(crate) struct Block {
    /// The position in the old data set. It is `None` if the address is not in the data set.
    pub(crate) old: Option<Position>,
    /// The number of bytes in the key.
    pub(crate) key_length: usize,
    /// The key and the data. The last block of the directory and of each member has none.
    pub(crate) bytes: Vec<u8>,
}

impl Block {
    /// Returns the key and the data.
    pub(crate) fn parts(&self) -> (&[u8], &[u8]) {
        self.bytes.split_at(self.key_length)
    }
}

/// A partitioned data set from a file.
pub(crate) struct Unload {
    /// The properties of the records.
    pub(crate) attributes: Attributes,
    /// The blocks of the directory, and then the blocks of the members.
    pub(crate) blocks: Vec<Block>,
    /// The number of blocks with entries at the start of the directory.
    pub(crate) directory: usize,
}

impl Unload {
    /// Reads a file that the program IEBCOPY made. It must not have the length fields of blocks
    /// and records.
    ///
    /// - `file`: the contents of the file.
    pub(crate) fn from_unload(file: &[u8]) -> io::Result<Self> {
        let (description, rest) =
            file.split_at_checked(DESCRIPTION_LENGTH).ok_or_else(incomplete)?;
        let (extents, blocks) = rest.split_at_checked(EXTENTS_LENGTH).ok_or_else(incomplete)?;
        Self::new(description, extents, [blocks])
    }

    /// Reads a file that the command TRANSMIT made.
    ///
    /// - `file`: the contents of the file.
    pub(crate) fn from_transmission(file: &[u8]) -> io::Result<Self> {
        let records = transmitted_records(file)?;
        let [description, extents, blocks @ ..] = records.as_slice() else {
            return Err(incomplete());
        };
        Self::new(description, extents, blocks.iter().map(Vec::as_slice))
    }

    /// Reads the records of the program IEBCOPY.
    ///
    /// - `description`, `extents`: the first two records.
    /// - `records`: the records with the blocks. One record can contain more than one block.
    fn new<'a>(
        description: &[u8],
        extents: &[u8],
        records: impl IntoIterator<Item = &'a [u8]>,
    ) -> io::Result<Self> {
        let (attributes, heads) = read_description(description)?;
        let extents = read_extents(extents, heads)?;
        let (mut blocks, mut directory) = (Vec::new(), None);
        for mut record in records {
            while !record.is_empty() {
                let (header, rest) =
                    record.split_first_chunk::<BLOCK_HEADER>().ok_or_else(incomplete)?;
                let key_length = usize::from(header[9]);
                let length = key_length + usize::from(half(header, 10));
                let (bytes, rest) = rest.split_at_checked(length).ok_or_else(incomplete)?;
                if directory.is_none() {
                    // The block after the directory has neither an address nor data.
                    if *header == [0; BLOCK_HEADER] {
                        directory = Some(blocks.len());
                    } else if length != DIRECTORY_BLOCK || key_length != 8 {
                        return Err(invalid("a block of the directory is not correct"));
                    }
                }
                let track = u32::from(half(header, 4)) * heads + u32::from(half(header, 6));
                let old =
                    find_track(&extents, track).map(|track| Position { track, record: header[8] });
                blocks.push(Block { old, key_length, bytes: bytes.to_vec() });
                record = rest;
            }
        }
        let directory = directory.ok_or_else(incomplete)?;
        Ok(Self { attributes, blocks, directory })
    }
}

/// Makes the error for a file that ends too early.
fn incomplete() -> io::Error {
    invalid("the file is not complete")
}

/// Reads the record with the description. The second value is the number of tracks in a cylinder
/// of the old disk.
///
/// - `record`: the record.
fn read_description(record: &[u8]) -> io::Result<(Attributes, u32)> {
    /// The bytes that show that a file comes from IEBCOPY.
    const MARK: [u8; 3] = [0xCA, 0x6D, 0x0F];
    /// The bits of the first byte that are zero for the usual format.
    const OTHER_FORMAT: u8 = 0xC0;
    if ![DESCRIPTION_LENGTH, DESCRIPTION_LENGTH - 4].contains(&record.len()) || record[1..4] != MARK
    {
        return Err(invalid("the file does not contain the data of the program IEBCOPY"));
    }
    if record[0] & OTHER_FORMAT != 0 {
        return Err(invalid("the file contains a data set of the type PDSE, or it has errors"));
    }
    let attributes = Attributes {
        organization: Organization::from_bytes([record[4], record[5]]),
        block_length: half(record, 6),
        record_length: half(record, 8),
        format: record[10].into(),
        key_length: record[11],
    };
    Ok((attributes, half(record, 26).into()))
}

/// Reads the record with the extents of the old data set.
///
/// - `record`: the record.
/// - `heads`: the number of tracks in a cylinder of the old disk.
fn read_extents(record: &[u8], heads: u32) -> io::Result<Vec<Extent>> {
    /// The number of bytes before the extents, and in each extent.
    const START: usize = 16;
    const LENGTH: usize = 16;
    let count = usize::from(*record.first().ok_or_else(incomplete)?);
    if record.len() != EXTENTS_LENGTH || !(1..=16).contains(&count) {
        return Err(invalid("the record with the extents is not correct"));
    }
    let (extents, _) = record[START..].as_chunks::<LENGTH>();
    let read = |bytes: &[u8; LENGTH]| Extent {
        first: u32::from(half(bytes, 6)) * heads + u32::from(half(bytes, 8)),
        tracks: half(bytes, 14).into(),
    };
    Ok(extents.iter().take(count).map(read).collect())
}

/// Changes the number of a track from the start of the disk into the number in the data set. It
/// is `None` if the data set does not have the track.
///
/// - `extents`: the parts of the data set.
/// - `track`: the number of the track.
fn find_track(extents: &[Extent], track: u32) -> Option<u32> {
    let mut before = 0;
    for extent in extents {
        if let Some(position) = track.checked_sub(extent.first).filter(|at| *at < extent.tracks) {
            return Some(before + position);
        }
        before += extent.tracks;
    }
    None
}

/// Returns the records that the program IEBCOPY made, from a file of the command TRANSMIT.
///
/// - `file`: the contents of the file.
fn transmitted_records(file: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let (mut rest, mut records) = (file, Vec::new());
    // The number of the file with the data of IEBCOPY, and of the file that the loop reads.
    let (mut wanted, mut current) = (None, 0);
    loop {
        let (record, is_control) = read_record(&mut rest)?;
        if !is_control {
            if wanted == Some(current) {
                records.push(record);
            }
            continue;
        }
        match ControlRecord::named(&record) {
            Some(ControlRecord::File) if is_made_by_iebcopy(&record)? => {
                wanted = Some(u32::from_be_bytes(*record[6..].first_chunk().unwrap_or(&[0; 4])));
            }
            Some(ControlRecord::Data) => current += 1,
            Some(ControlRecord::End) => break,
            _ => {}
        }
    }
    if wanted.is_none() {
        return Err(invalid("the file does not contain a partitioned data set"));
    }
    Ok(records)
}

/// The control records that are necessary to find the data.
#[derive(Clone, Copy)]
enum ControlRecord {
    /// `INMR02` describes a file.
    File,
    /// `INMR03` comes before the data of a file.
    Data,
    /// `INMR06` is the last record.
    End,
}

impl ControlRecord {
    /// Finds the type of a control record. It is `None` if the record is not necessary.
    ///
    /// - `record`: the record.
    fn named(record: &[u8]) -> Option<Self> {
        /// The name `INMR0` in the character set of the guest. The digit after it is the type.
        const NAME: [u8; 5] = [0xC9, 0xD5, 0xD4, 0xD9, 0xF0];
        match record.strip_prefix(&NAME)?.first()? {
            0xF2 => Some(Self::File),
            0xF3 => Some(Self::Data),
            0xF6 => Some(Self::End),
            _ => None,
        }
    }
}

/// Reads a record, which can have more than one segment. The second value is true for a control
/// record.
///
/// - `file`: the rest of the file. The function moves it to the next record.
fn read_record(file: &mut &[u8]) -> io::Result<(Vec<u8>, bool)> {
    /// The bits in the second byte of a segment.
    const FIRST: u8 = 0x80;
    const LAST: u8 = 0x40;
    const CONTROL: u8 = 0x20;
    let (mut record, mut kind) = (Vec::new(), None);
    loop {
        let [length, flags] = *file.first_chunk().ok_or_else(incomplete)?;
        let segment = file.get(2..length.into()).ok_or_else(|| {
            if length < 2 { invalid("a segment of the file is not correct") } else { incomplete() }
        })?;
        let (is_first, is_control) = (flags & FIRST != 0, flags & CONTROL != 0);
        if is_first != kind.is_none() || kind.is_some_and(|kind| kind != is_control) {
            return Err(invalid("the segments of the file do not have the correct sequence"));
        }
        kind = Some(is_control);
        record.extend_from_slice(segment);
        *file = &file[length.into()..];
        if flags & LAST != 0 {
            return Ok((record, is_control));
        }
    }
}

/// Returns true if a record of the type [`ControlRecord::File`] describes data of IEBCOPY.
///
/// - `record`: the record. After its name and the number of the file, it has fields: two bytes
///   with the type, two bytes with the number of values, and the values with their lengths.
fn is_made_by_iebcopy(record: &[u8]) -> io::Result<bool> {
    /// The type of the field with the name of the program.
    const PROGRAM: u16 = 0x1028;
    /// The name `IEBCOPY` in the character set of the guest.
    const IEBCOPY: [u8; 7] = [0xC9, 0xC5, 0xC2, 0xC3, 0xD6, 0xD7, 0xE8];
    /// Reads two bytes as a number, and moves to the bytes after them.
    ///
    /// - `rest`: the rest of the record.
    fn number(rest: &mut &[u8]) -> io::Result<u16> {
        let (bytes, after) = rest.split_first_chunk().ok_or_else(incomplete)?;
        *rest = after;
        Ok(u16::from_be_bytes(*bytes))
    }
    let mut rest = record.get(10..).ok_or_else(incomplete)?;
    while !rest.is_empty() {
        let (kind, count) = (number(&mut rest)?, number(&mut rest)?);
        for _ in 0..count {
            let length = number(&mut rest)?;
            let (value, after) = rest.split_at_checked(length.into()).ok_or_else(incomplete)?;
            if kind == PROGRAM && value == IEBCOPY {
                return Ok(true);
            }
            rest = after;
        }
    }
    Ok(false)
}
