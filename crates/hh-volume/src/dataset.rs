// SPDX-License-Identifier: QPL-1.0
// DASDLS.C    (C) Copyright Roger Bowler, 1999-2012
//             (C) and others 2013-2023
// Copyright 2000-2009 by Malcolm Beattie
// DASDBLKS.H   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdls.c and dasdblks.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The labels of a data set in the table of contents.

use std::fmt;

use hh_text::CodePage;

use crate::{Position, half};

/// The number of bytes in the name of a data set, which is the key of its label.
pub(crate) const NAME_LENGTH: usize = 44;
/// The number of bytes in the description of an extent.
const EXTENT_LENGTH: usize = 10;

/// The positions of the fields in the data of a label. They start after the name.
mod field {
    /// The format of the label: `1`, or `8` if more labels with a different format follow.
    pub const FORMAT: usize = 0;
    pub const CREATED: usize = 9;
    pub const EXPIRES: usize = 12;
    pub const EXTENT_COUNT: usize = 15;
    pub const REFERENCED: usize = 31;
    pub const ORGANIZATION: usize = 38;
    pub const RECORD_FORMAT: usize = 40;
    pub const BLOCK_LENGTH: usize = 42;
    pub const RECORD_LENGTH: usize = 44;
    pub const KEY_LENGTH: usize = 46;
    /// The track and the record of the last block.
    pub const LAST: usize = 54;
    /// The highest byte of the number of the last track, for a large data set.
    pub const LAST_TRACK_HIGH: usize = 60;
    pub const EXTENTS: usize = 61;
    /// The address of the label with more extents.
    pub const NEXT: usize = 91;
    pub const END: usize = 96;
}

/// A date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    /// The year.
    pub year: u16,
    /// The day in the year, from 1.
    pub day: u16,
}

impl Date {
    /// Reads a date. It is `None` if the label has no date.
    ///
    /// - `bytes`: the year after 1900, and two bytes with the day.
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let day = half(bytes, 1);
        (bytes[0] != 0 || day != 0).then(|| Self { year: 1900 + u16::from(bytes[0]), day })
    }
}

impl fmt::Display for Date {
    /// Shows the date as year, month and day. A program can write a day that does not exist. The
    /// result then contains only the number of the day.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        let february = if is_leap { 29 } else { 28 };
        let mut day = self.day;
        for (month, length) in (1..).zip([31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]) {
            if (1..=length).contains(&day) {
                return f.pad(&format!("{:04}-{month:02}-{day:02}", self.year));
            }
            day = day.saturating_sub(length);
        }
        f.pad(&format!("{:04}.{:03}", self.year, self.day))
    }
}

/// The organization of a data set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Organization {
    /// The records have one sequence.
    Sequential,
    /// The data set has members and a directory.
    Partitioned,
    /// A program uses the address of each block.
    Direct,
    /// The data set has an index.
    Indexed,
    /// The data set belongs to VSAM.
    Vsam,
    /// The label does not have the organization.
    Unknown,
}

impl Organization {
    /// Reads the organization.
    ///
    /// - `bytes`: the two bytes from the label.
    fn from_bytes(bytes: [u8; 2]) -> Self {
        match bytes {
            [_, second] if second & 0x08 != 0 => Self::Vsam,
            [first, _] if first & 0x80 != 0 => Self::Indexed,
            [first, _] if first & 0x40 != 0 => Self::Sequential,
            [first, _] if first & 0x20 != 0 => Self::Direct,
            [first, _] if first & 0x02 != 0 => Self::Partitioned,
            _ => Self::Unknown,
        }
    }
}

impl fmt::Display for Organization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Sequential => "PS",
            Self::Partitioned => "PO",
            Self::Direct => "DA",
            Self::Indexed => "IS",
            Self::Vsam => "VS",
            Self::Unknown => "-",
        })
    }
}

/// How the length of a record is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    /// All records have the same length.
    Fixed,
    /// Each record starts with its length.
    Variable,
    /// A block is one record.
    Undefined,
}

/// The format of the records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordFormat(u8);

impl RecordFormat {
    /// A block contains more than one record.
    const BLOCKED: u8 = 0x10;
    /// A record of variable length can be in more than one block. For records of fixed length,
    /// all blocks are full.
    const SPANNED: u8 = 0x08;

    /// Returns how the length of a record is known.
    pub fn kind(self) -> RecordKind {
        match self.0 & 0xC0 {
            0x80 => RecordKind::Fixed,
            0x40 => RecordKind::Variable,
            _ => RecordKind::Undefined,
        }
    }

    /// Returns true if a record can be in more than one block.
    pub fn is_spanned(self) -> bool {
        self.kind() == RecordKind::Variable && self.0 & Self::SPANNED != 0
    }
}

impl From<u8> for RecordFormat {
    fn from(byte: u8) -> Self {
        Self(byte)
    }
}

impl fmt::Display for RecordFormat {
    /// Shows the usual letters, such as `FB`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// The bits after the kind, and their letters: blocked, spanned or standard, control
        /// characters of ANSI or of the machine, and records in more than one track.
        const LETTERS: [(u8, char); 5] = [
            (RecordFormat::BLOCKED, 'B'),
            (RecordFormat::SPANNED, 'S'),
            (0x04, 'A'),
            (0x02, 'M'),
            (0x20, 'T'),
        ];
        let kind = match self.kind() {
            RecordKind::Fixed => 'F',
            RecordKind::Variable => 'V',
            RecordKind::Undefined => 'U',
        };
        let letters = LETTERS.into_iter().filter(|(bit, _)| self.0 & bit != 0);
        f.pad(&std::iter::once(kind).chain(letters.map(|(_, letter)| letter)).collect::<String>())
    }
}

/// A part of a data set on the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    /// The number of the first track from the start of the disk.
    pub first: u32,
    /// The number of tracks.
    pub tracks: u32,
}

impl Extent {
    /// Reads the description of an extent. It is `None` if the description is empty.
    ///
    /// - `bytes`: the type, the sequence number, and the cylinder and the head of the first and
    ///   of the last track.
    /// - `heads`: the number of tracks in a cylinder.
    pub(crate) fn from_bytes(bytes: &[u8], heads: u32) -> Option<Self> {
        let track =
            |start| u32::from(half(bytes, start)) * heads + u32::from(half(bytes, start + 2));
        let (first, last) = (track(2), track(6));
        (bytes[0] != 0 && last >= first).then(|| Self { first, tracks: last - first + 1 })
    }
}

/// A data set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dataset {
    /// The name.
    pub name: String,
    /// The organization.
    pub organization: Organization,
    /// The format of the records.
    pub format: RecordFormat,
    /// The number of bytes in a record. It is the largest number if the lengths are different,
    /// and can be zero.
    pub record_length: u16,
    /// The largest number of bytes in a block.
    pub block_length: u16,
    /// The number of bytes in the key of a block.
    pub key_length: u8,
    /// The day when a program made the data set.
    pub created: Option<Date>,
    /// The day after which a program can delete the data set.
    pub expires: Option<Date>,
    /// The day when a program used the data set last.
    pub referenced: Option<Date>,
    /// The last block. It is `None` if the label does not have it.
    pub last: Option<Position>,
    /// The parts on the disk.
    pub extents: Vec<Extent>,
}

impl Dataset {
    /// Reads a label. The result is `None` if the record is not the first label of a data set.
    /// The second value is the address of the label with more extents, if there is one.
    ///
    /// - `key`, `data`: the record in the table of contents.
    /// - `heads`: the number of tracks in a cylinder.
    /// - `page`: the character sets of the host and of the guest.
    pub(crate) fn from_label(
        key: &[u8],
        data: &[u8],
        heads: u32,
        page: &CodePage,
    ) -> Option<(Self, Option<[u8; 5]>)> {
        /// The character codes of `1` and `8` in the guest.
        const FORMATS: [u8; 2] = [0xF1, 0xF8];
        if key.len() != NAME_LENGTH
            || data.len() != field::END
            || !FORMATS.contains(&data[field::FORMAT])
        {
            return None;
        }
        let date = |start: usize| Date::from_bytes(&data[start..start + 3]);
        let last = Position {
            track: u32::from(data[field::LAST_TRACK_HIGH]) << 16
                | u32::from(half(data, field::LAST)),
            record: data[field::LAST + 2],
        };
        let extents = extents(&data[field::EXTENTS..field::NEXT], heads);
        let more = usize::from(data[field::EXTENT_COUNT]) > extents.len();
        let next =
            data[field::NEXT..].first_chunk().copied().filter(|next| more && *next != [0; 5]);
        let dataset = Self {
            name: text(key, page),
            organization: Organization::from_bytes([
                data[field::ORGANIZATION],
                data[field::ORGANIZATION + 1],
            ]),
            format: data[field::RECORD_FORMAT].into(),
            record_length: half(data, field::RECORD_LENGTH),
            block_length: half(data, field::BLOCK_LENGTH),
            key_length: data[field::KEY_LENGTH],
            created: date(field::CREATED),
            expires: date(field::EXPIRES),
            referenced: date(field::REFERENCED),
            last: (last != Position { track: 0, record: 0 }).then_some(last),
            extents,
        };
        Some((dataset, next))
    }

    /// Adds the extents from a label that follows the first one. The result is the address of the
    /// next label, if there is one.
    ///
    /// - `key`, `data`: the record in the table of contents.
    /// - `heads`: the number of tracks in a cylinder.
    pub(crate) fn add_label(&mut self, key: &[u8], data: &[u8], heads: u32) -> Option<[u8; 5]> {
        /// The number of bytes before the extents in the key.
        const START: usize = 4;
        /// The character code of `3`, which shows that the label has extents.
        const WITH_EXTENTS: u8 = 0xF3;
        if key.len() != NAME_LENGTH || data.len() != field::END {
            return None;
        }
        if data[0] == WITH_EXTENTS {
            self.extents.extend(extents(&key[START..], heads));
            self.extents.extend(extents(&data[1..field::NEXT], heads));
        }
        data[field::NEXT..].first_chunk().copied().filter(|next| *next != [0; 5])
    }

    /// Returns the number of tracks.
    pub fn tracks(&self) -> u32 {
        self.extents.iter().map(|extent| extent.tracks).sum()
    }

    /// Returns the number of tracks that contain data.
    pub fn used_tracks(&self) -> u32 {
        self.last.map_or(0, |last| last.track + 1)
    }

    /// Changes the number of a track in the data set into the number from the start of the disk.
    /// It is `None` if the data set does not have the track.
    ///
    /// - `track`: the number of the track, from 0.
    pub(crate) fn locate(&self, track: u32) -> Option<u32> {
        let mut rest = track;
        for extent in &self.extents {
            if rest < extent.tracks {
                return Some(extent.first + rest);
            }
            rest -= extent.tracks;
        }
        None
    }
}

/// Reads the descriptions of extents.
///
/// - `bytes`: the descriptions.
/// - `heads`: the number of tracks in a cylinder.
fn extents(bytes: &[u8], heads: u32) -> Vec<Extent> {
    let (parts, _) = bytes.as_chunks::<EXTENT_LENGTH>();
    parts.iter().filter_map(|part| Extent::from_bytes(part, heads)).collect()
}

/// Converts a name to the character set of the host, and removes the blanks at its end. Some
/// programs write names that are not text. The result then contains `%` and the number of each
/// byte that is not a character, thus different names stay different.
///
/// - `bytes`: the name.
/// - `page`: the character sets of the host and of the guest.
pub(crate) fn text(bytes: &[u8], page: &CodePage) -> String {
    /// The character code of a blank in the guest.
    const BLANK: u8 = 0x40;
    let length =
        bytes.iter().rposition(|&byte| byte != BLANK && byte != 0).map_or(0, |end| end + 1);
    let bytes = &bytes[..length];
    let mut decoded = bytes.to_vec();
    page.decode(&mut decoded);
    let is_text = |byte: u8| (byte.is_ascii_graphic() || byte == b' ') && byte != b'%';
    let characters = bytes.iter().zip(decoded).map(|(byte, decoded)| {
        if is_text(decoded) { char::from(decoded).to_string() } else { format!("%{byte:02X}") }
    });
    characters.collect()
}
