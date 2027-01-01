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

use super::invalid;

/// The number of bytes in the header.
pub(super) const HEADER_LENGTH: usize = 512;
/// The number of digits in the serial number of a disk.
pub const SERIAL_LENGTH: usize = 12;
/// The serial number of a disk: digits in the character set of the host.
pub type SerialNumber = [u8; SERIAL_LENGTH];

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

/// The texts at the start of a file: the text for the kind, and if the file can be larger than
/// the usual limit.
const IDENTIFIERS: [(&[u8; 8], Kind, bool); 6] = [
    (b"CKD_P370", Kind::Plain, false),
    (b"CKD_P064", Kind::Plain, true),
    (b"CKD_C370", Kind::Compressed, false),
    (b"CKD_C064", Kind::Compressed, true),
    (b"CKD_S370", Kind::Shadow, false),
    (b"CKD_S064", Kind::Shadow, true),
];

/// The header. The numbers in the file start with their lowest byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VolumeHeader {
    pub(super) kind: Kind,
    /// The file can be larger than 2 GB, or than 4 GB if it is compressed.
    pub(super) is_large: bool,
    pub(super) heads: u32,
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
        let (_, kind, is_large) = IDENTIFIERS
            .into_iter()
            .find(|(text, ..)| bytes.starts_with(*text))
            .ok_or_else(|| invalid("the file is not an image of a disk with tracks"))?;
        let word = |start: usize| {
            u32::from_le_bytes(*bytes[start..].first_chunk().expect("the header has the field"))
        };
        let header = Self {
            kind,
            is_large,
            heads: word(8),
            track_size: word(12),
            device_type: bytes[16],
            sequence: bytes[17],
            last_cylinder: u16::from_le_bytes([bytes[18], bytes[19]]),
            serial: *bytes[20..].first_chunk().expect("the header has the field"),
        };
        if header.heads == 0 || header.track_size == 0 {
            return Err(invalid("the header of the disk image is not correct"));
        }
        Ok(header)
    }

    /// Returns the bytes of the header.
    pub(super) fn to_bytes(&self) -> [u8; HEADER_LENGTH] {
        let mut bytes = [0; HEADER_LENGTH];
        let (text, ..) = IDENTIFIERS
            .into_iter()
            .find(|(_, kind, is_large)| (*kind, *is_large) == (self.kind, self.is_large))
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
