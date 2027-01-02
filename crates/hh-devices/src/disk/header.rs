// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// DASDBLKS.H   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from ckddasd.c and dasdblks.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The header at the start of each file of a disk image.

use std::fs::File;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::Path;

use hh_host::file::read_at;

use super::{Geometry, block, invalid};

/// The number of bytes in the header.
pub(super) const HEADER_LENGTH: usize = 512;
/// The number of digits in the serial number of a disk.
pub const SERIAL_LENGTH: usize = 12;
/// The serial number of a disk: digits in the character set of the host.
pub type SerialNumber = [u8; SERIAL_LENGTH];

/// The number of bytes in a block of a disk without tracks.
pub const BLOCK_LENGTH: usize = 512;
/// The number of blocks that a compressed disk image puts together.
pub(super) const GROUP_BLOCKS: u32 = 120;
/// The largest number of cylinders.
const MOST_CYLINDERS: u32 = 0x1_0000;
/// The largest number of blocks.
const MOST_BLOCKS: u32 = i32::MAX as u32;

/// The parts of a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Medium {
    /// Tracks with records of different lengths.
    Tracks,
    /// Blocks that all have the same length.
    Blocks,
}

/// The kind of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The tracks are not compressed.
    Plain,
    /// The tracks are compressed.
    Compressed,
    /// The file contains only the changes of a compressed disk.
    Shadow,
}

/// The texts at the start of a file: the text, the parts of the disk, the kind, and if the file
/// can be larger than the usual limit. A plain disk with blocks has no header.
const IDENTIFIERS: [(&[u8; 8], Medium, Kind, bool); 10] = [
    (b"CKD_P370", Medium::Tracks, Kind::Plain, false),
    (b"CKD_P064", Medium::Tracks, Kind::Plain, true),
    (b"CKD_C370", Medium::Tracks, Kind::Compressed, false),
    (b"CKD_C064", Medium::Tracks, Kind::Compressed, true),
    (b"CKD_S370", Medium::Tracks, Kind::Shadow, false),
    (b"CKD_S064", Medium::Tracks, Kind::Shadow, true),
    (b"FBA_C370", Medium::Blocks, Kind::Compressed, false),
    (b"FBA_C064", Medium::Blocks, Kind::Compressed, true),
    (b"FBA_S370", Medium::Blocks, Kind::Shadow, false),
    (b"FBA_S064", Medium::Blocks, Kind::Shadow, true),
];

/// Returns true if a file has a header. The file can be shorter than a header.
///
/// - `path`: the name of the file.
pub(super) fn has_header(path: &Path) -> io::Result<bool> {
    let mut text = [0; 8];
    match read_at(&File::open(path)?, &mut text, 0) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        result => result.map(|()| IDENTIFIERS.iter().any(|(known, ..)| **known == text)),
    }
}

/// The header. The numbers in the file start with their lowest byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VolumeHeader {
    pub(super) medium: Medium,
    pub(super) kind: Kind,
    /// The file can be larger than 2 GB, or than 4 GB if it is compressed.
    pub(super) is_large: bool,
    /// The number of tracks in a cylinder. For a disk with blocks, it is the number of blocks.
    pub(super) heads: u32,
    /// The number of bytes in a track or in a block.
    pub(super) track_size: u32,
    /// The last two digits of the device type.
    pub(super) device_type: u8,
    /// The position of the file in the disk, from 1. It is zero if the disk has only one file.
    pub(super) sequence: u8,
    /// The last cylinder in the file. It is zero in the last file.
    pub(super) last_cylinder: u16,
    pub(super) serial: SerialNumber,
}

impl VolumeHeader {
    /// Reads the header of a file.
    ///
    /// - `path`: the name of the file.
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        let mut bytes = [0; HEADER_LENGTH];
        read_at(&File::open(path)?, &mut bytes, 0).map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => invalid("the file is too short for a disk image"),
            _ => error,
        })?;
        Self::from_bytes(&bytes)
    }

    /// Reads the fields of a header.
    ///
    /// - `bytes`: the bytes of the header.
    fn from_bytes(bytes: &[u8; HEADER_LENGTH]) -> io::Result<Self> {
        let (_, medium, kind, is_large) = IDENTIFIERS
            .into_iter()
            .find(|(text, ..)| bytes.starts_with(*text))
            .ok_or_else(|| invalid("the file is not an image of a disk with tracks"))?;
        let word = |start: usize| {
            u32::from_le_bytes(*bytes[start..].first_chunk().expect("the header has the field"))
        };
        let header = Self {
            medium,
            kind,
            is_large,
            heads: word(8),
            track_size: word(12),
            device_type: bytes[16],
            sequence: bytes[17],
            last_cylinder: u16::from_le_bytes([bytes[18], bytes[19]]),
            serial: *bytes[20..].first_chunk().expect("the header has the field"),
        };
        let is_block = header.track_size as usize == BLOCK_LENGTH;
        if header.heads == 0
            || header.track_size == 0
            || (header.medium == Medium::Blocks && !is_block)
        {
            return Err(invalid("the header of the disk image is not correct"));
        }
        Ok(header)
    }

    /// Returns the bytes of the header.
    pub(super) fn to_bytes(&self) -> [u8; HEADER_LENGTH] {
        let mut bytes = [0; HEADER_LENGTH];
        let (text, ..) = IDENTIFIERS
            .into_iter()
            .find(|(_, medium, kind, is_large)| {
                (*medium, *kind, *is_large) == (self.medium, self.kind, self.is_large)
            })
            .expect("each kind has a text");
        bytes[..8].copy_from_slice(text);
        bytes[8..12].copy_from_slice(&self.heads.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.track_size.to_le_bytes());
        bytes[16] = self.device_type;
        bytes[17] = self.sequence;
        bytes[18..20].copy_from_slice(&self.last_cylinder.to_le_bytes());
        bytes[20..32].copy_from_slice(&self.serial);
        bytes
    }

    /// Returns the number of images in a file: one for each track, or one for each group of
    /// blocks. It is `None` if the disk is empty or too large.
    ///
    /// - `size`: the number of cylinders or of blocks.
    pub(super) fn images(&self, size: u32) -> Option<u32> {
        let most = if self.medium == Medium::Tracks { MOST_CYLINDERS } else { MOST_BLOCKS };
        if !(1..=most).contains(&size) {
            return None;
        }
        match self.medium {
            Medium::Tracks => size.checked_mul(self.heads),
            Medium::Blocks => Some(size.div_ceil(GROUP_BLOCKS)),
        }
    }

    /// Returns the dimensions of the disk.
    ///
    /// - `size`: the number of cylinders or of blocks.
    pub(super) fn geometry(&self, size: u32) -> Geometry {
        match self.medium {
            Medium::Tracks => Geometry {
                cylinders: size,
                heads: self.heads,
                track_size: self.track_size as usize,
            },
            Medium::Blocks => block::geometry(size, GROUP_BLOCKS),
        }
    }

    /// Returns the serial number, or a random one if the header does not have it.
    pub(super) fn serial_or_random(&self) -> SerialNumber {
        if self.serial == [0; SERIAL_LENGTH] { random_serial() } else { self.serial }
    }
}

/// Makes a random serial number.
pub(super) fn random_serial() -> SerialNumber {
    // The standard library gives a different random state to each value of this type.
    let number = RandomState::new().hash_one(()) % 10_u64.pow(SERIAL_LENGTH as u32);
    let digits = format!("{number:012}");
    *digits.as_bytes().first_chunk().expect("the text has 12 digits")
}
