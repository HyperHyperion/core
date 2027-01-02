// SPDX-License-Identifier: QPL-1.0
// CCKD.H      (C) Copyright "Fish" (David B. Trout), 2018-2022
// CCKD64.H    (C) Copyright "Fish" (David B. Trout), 2018-2022
// Translated to Rust from cckd.h and cckd64.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The numbers and the tables in the file of a compressed disk image.
//!
//! After the header of the disk, the file has a second header and the first table. Each entry of
//! the first table is the position of a second table, which has the positions of 256 tracks.

/// The number of entries in a second table.
pub(super) const TABLE_ENTRIES: usize = 256;
/// The number of bytes in the second header.
pub(super) const SECOND_HEADER_LENGTH: usize = 512;
/// The text at the start of a list of free spaces.
pub(super) const FREE_SPACE_MARK: [u8; 8] = *b"FREE_BLK";
/// The version, the release and the modification of the format.
const FORMAT_VERSION: [u8; 3] = [0, 3, 1];

/// The bits in the option byte of the second header.
pub(super) mod option {
    /// Each number starts with its highest byte.
    pub(in super::super) const BIG_ENDIAN: u8 = 0x02;
    /// A program wrote to the file after the last check.
    pub(in super::super) const WRITTEN: u8 = 0x40;
    /// A program did not complete its changes of the file.
    pub(in super::super) const OPEN: u8 = 0x80;
}

/// How the file contains its numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    /// A position has eight bytes. Thus the file can be larger than 4 GB.
    pub(super) is_large: bool,
    /// A number starts with its highest byte.
    pub(super) is_big_endian: bool,
}

impl Layout {
    /// Returns the number of bytes in a position.
    pub(super) fn position_length(self) -> usize {
        if self.is_large { 8 } else { 4 }
    }

    /// Returns the number of bytes in an entry of a second table.
    pub(super) fn entry_length(self) -> usize {
        2 * self.position_length()
    }

    /// Returns the number of bytes in a second table.
    pub(super) fn table_length(self) -> usize {
        TABLE_ENTRIES * self.entry_length()
    }

    /// Returns the largest size of a file. The highest position has a special function.
    pub(super) fn largest_file(self) -> u64 {
        if self.is_large { i64::MAX as u64 } else { u32::MAX as u64 - 1 }
    }

    /// Reads a number.
    ///
    /// - `bytes`: the bytes of the number. The function removes them from this slice.
    /// - `length`: the number of bytes, which is 8 or less.
    pub(super) fn get(self, bytes: &mut &[u8], length: usize) -> u64 {
        let (number, rest) = bytes.split_at(length);
        *bytes = rest;
        let add = |value: u64, byte: &u8| value << 8 | u64::from(*byte);
        if self.is_big_endian {
            number.iter().fold(0, add)
        } else {
            number.iter().rev().fold(0, add)
        }
    }

    /// Adds a number to some bytes.
    ///
    /// - `bytes`: the bytes before the number.
    /// - `value`: the number. The function ignores the bits that do not fit.
    /// - `length`: the number of bytes, which is 8 or less.
    pub(super) fn put(self, bytes: &mut Vec<u8>, value: u64, length: usize) {
        if self.is_big_endian {
            bytes.extend_from_slice(&value.to_be_bytes()[8 - length..]);
        } else {
            bytes.extend_from_slice(&value.to_le_bytes()[..length]);
        }
    }
}

/// The place of a table or of a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// There are only empty tracks, which use no space.
    Empty,
    /// The file before this one in the sequence of shadow files has the data.
    Below,
    /// The position in this file.
    At(u64),
}

impl Place {
    /// Reads a place.
    ///
    /// - `layout`: the layout of the numbers.
    /// - `bytes`: the bytes. The function removes the place from this slice.
    pub(super) fn get(layout: Layout, bytes: &mut &[u8]) -> Self {
        let length = layout.position_length();
        match layout.get(bytes, length) {
            0 => Self::Empty,
            position if position == u64::MAX >> (64 - 8 * length) => Self::Below,
            position => Self::At(position),
        }
    }

    /// Adds the place to some bytes.
    ///
    /// - `layout`: the layout of the numbers.
    /// - `bytes`: the bytes before the place.
    pub(super) fn put(self, layout: Layout, bytes: &mut Vec<u8>) {
        let position = match self {
            Self::Empty => 0,
            Self::Below => u64::MAX,
            Self::At(position) => position,
        };
        layout.put(bytes, position, layout.position_length());
    }
}

/// An entry of a second table: the place of a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) place: Place,
    /// The number of bytes in the compressed track. If the track is empty, this is the format of
    /// the empty track.
    pub(super) length: u16,
    /// The number of bytes that the file reserves for the track.
    pub(super) size: u16,
}

impl Entry {
    /// The entry for a track of the file before this one.
    pub(super) const BELOW: Self = Self { place: Place::Below, length: u16::MAX, size: u16::MAX };

    /// Makes the entry of an empty track.
    ///
    /// - `format`: the format of the empty track.
    pub(super) fn empty(format: u8) -> Self {
        Self { place: Place::Empty, length: format.into(), size: format.into() }
    }

    /// Reads an entry.
    ///
    /// - `layout`: the layout of the numbers.
    /// - `bytes`: the bytes of the entry.
    pub(super) fn from_bytes(layout: Layout, mut bytes: &[u8]) -> Self {
        let place = Place::get(layout, &mut bytes);
        let length = layout.get(&mut bytes, 2) as u16;
        let size = layout.get(&mut bytes, 2) as u16;
        Self { place, length, size }
    }

    /// Adds the entry to some bytes.
    ///
    /// - `layout`: the layout of the numbers.
    /// - `bytes`: the bytes before the entry.
    pub(super) fn put(self, layout: Layout, bytes: &mut Vec<u8>) {
        self.place.put(layout, bytes);
        layout.put(bytes, self.length.into(), 2);
        layout.put(bytes, self.size.into(), 2);
        if layout.is_large {
            // These bytes have no function.
            layout.put(bytes, if self == Self::BELOW { u64::MAX } else { 0 }, 4);
        }
    }
}

/// The free space in a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FreeTotals {
    /// The position of the list of free spaces. It is zero if there is no list.
    pub(super) list: u64,
    /// All free bytes.
    pub(super) total: u64,
    /// The number of bytes in the largest free space.
    pub(super) largest: u64,
    /// The number of free spaces.
    pub(super) count: u64,
    /// The free bytes that the file reserves for tracks.
    pub(super) reserved: u64,
}

/// The second header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SecondHeader {
    pub(super) options: u8,
    /// The number of entries in the first table.
    pub(super) tables: u32,
    /// The number of cylinders. For a disk with blocks, it is the number of blocks.
    pub(super) cylinders: u32,
    /// The number of bytes in the file, without the list of free spaces.
    pub(super) size: u64,
    /// The number of bytes that the headers, the tables and the tracks use.
    pub(super) used: u64,
    pub(super) free: FreeTotals,
    /// The usual format of an empty track.
    pub(super) empty_format: u8,
    /// The code of the compression method.
    pub(super) method: u8,
    /// The level of the compression. If it is not from 1 to 9, the method uses its usual level.
    pub(super) level: i16,
}

impl SecondHeader {
    /// Reads the header. It returns also the layout of the numbers in the file.
    ///
    /// - `is_large`: a position has eight bytes.
    /// - `bytes`: the bytes of the header.
    pub(super) fn from_bytes(is_large: bool, bytes: &[u8; SECOND_HEADER_LENGTH]) -> (Self, Layout) {
        let options = bytes[3];
        let layout = Layout { is_large, is_big_endian: options & option::BIG_ENDIAN != 0 };
        let rest = &mut &bytes[4..];
        let tables = layout.get(rest, 4) as u32;
        // All second tables have the same number of entries.
        layout.get(rest, 4);
        // The number of cylinders always starts with its lowest byte.
        let little = Layout { is_big_endian: false, ..layout };
        let mut cylinders = if is_large { little.get(rest, 4) as u32 } else { 0 };
        let mut number = || layout.get(rest, layout.position_length());
        let (size, used) = (number(), number());
        let free = FreeTotals {
            list: number(),
            total: number(),
            largest: number(),
            count: number(),
            reserved: number(),
        };
        if !is_large {
            cylinders = little.get(rest, 4) as u32;
        }
        let empty_format = layout.get(rest, 1) as u8;
        let method = layout.get(rest, 1) as u8;
        let level = layout.get(rest, 2) as i16;
        let header =
            Self { options, tables, cylinders, size, used, free, empty_format, method, level };
        (header, layout)
    }

    /// Returns the bytes of the header.
    ///
    /// - `layout`: the layout of the numbers.
    pub(super) fn to_bytes(&self, layout: Layout) -> Vec<u8> {
        let mut bytes = FORMAT_VERSION.to_vec();
        bytes.push(self.options);
        layout.put(&mut bytes, self.tables.into(), 4);
        layout.put(&mut bytes, TABLE_ENTRIES as u64, 4);
        if layout.is_large {
            bytes.extend_from_slice(&self.cylinders.to_le_bytes());
        }
        let FreeTotals { list, total, largest, count, reserved } = self.free;
        for number in [self.size, self.used, list, total, largest, count, reserved] {
            layout.put(&mut bytes, number, layout.position_length());
        }
        if !layout.is_large {
            bytes.extend_from_slice(&self.cylinders.to_le_bytes());
        }
        bytes.extend_from_slice(&[self.empty_format, self.method]);
        layout.put(&mut bytes, self.level as u64, 2);
        bytes.resize(SECOND_HEADER_LENGTH, 0);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All layouts.
    const LAYOUTS: [Layout; 4] = [
        Layout { is_large: false, is_big_endian: false },
        Layout { is_large: false, is_big_endian: true },
        Layout { is_large: true, is_big_endian: false },
        Layout { is_large: true, is_big_endian: true },
    ];

    #[test]
    fn a_header_keeps_its_fields() {
        for layout in LAYOUTS {
            let free = FreeTotals { list: 3, total: 4, largest: 5, count: 6, reserved: 7 };
            let header = SecondHeader {
                options: if layout.is_big_endian { option::BIG_ENDIAN } else { 0 },
                tables: 8,
                cylinders: 1113,
                size: 0x1_0002,
                used: 0x1_0001,
                free,
                empty_format: 1,
                method: 2,
                level: -1,
            };
            let bytes = header.to_bytes(layout);
            let result = SecondHeader::from_bytes(layout.is_large, bytes[..].try_into().unwrap());
            assert_eq!(result, (header, layout));
            // The positions of these fields are part of the format.
            let cylinders = if layout.is_large { 12 } else { 40 };
            assert_eq!(bytes[cylinders..cylinders + 4], 1113_u32.to_le_bytes());
            assert_eq!(bytes[if layout.is_large { 73 } else { 45 }], 2);
        }
    }

    #[test]
    fn an_entry_keeps_its_fields() {
        for layout in LAYOUTS {
            for entry in [
                Entry::BELOW,
                Entry::empty(1),
                Entry { place: Place::At(0x1234_5678), length: 0x1122, size: 0x3344 },
            ] {
                let mut bytes = Vec::new();
                entry.put(layout, &mut bytes);
                assert_eq!(bytes.len(), layout.entry_length());
                assert_eq!(Entry::from_bytes(layout, &bytes), entry);
            }
        }
    }
}
