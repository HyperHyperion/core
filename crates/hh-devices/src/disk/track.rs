// SPDX-License-Identifier: QPL-1.0
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// DASDBLKS.H   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdutil.c and dasdblks.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The image of a track, which contains the records.
//!
//! An image starts with the home address: a zero byte, the cylinder and the head. The records
//! follow, and eight bytes of ones show the end of the last record. The remaining bytes have no
//! function. A record has a count field of eight bytes, a key and the data.

/// The number of bytes in the home address.
pub const HOME_LENGTH: usize = 5;
/// The number of bytes in a count field.
pub const COUNT_LENGTH: usize = 8;
/// The bytes after the last record.
pub const END_OF_TRACK: [u8; COUNT_LENGTH] = [0xFF; COUNT_LENGTH];

/// Makes the home address of a track.
///
/// - `cylinder`: the cylinder.
/// - `head`: the head.
pub fn home_address(cylinder: u32, head: u32) -> [u8; HOME_LENGTH] {
    let [_, _, c0, c1] = cylinder.to_be_bytes();
    let [_, _, h0, h1] = head.to_be_bytes();
    [0, c0, c1, h0, h1]
}

/// The count field, which is the identification of a record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    /// The cylinder. A program can write a number that is not that of the track.
    pub cylinder: u16,
    /// The head. A program can write a number that is not that of the track.
    pub head: u16,
    /// The number of the record.
    pub record: u8,
    /// The number of bytes in the key. It is zero if the record has no key.
    pub key_length: u8,
    /// The number of bytes in the data.
    pub data_length: u16,
}

impl Count {
    /// Reads a count field.
    ///
    /// - `bytes`: the bytes of the field.
    pub fn from_bytes(bytes: [u8; COUNT_LENGTH]) -> Self {
        let [c0, c1, h0, h1, record, key_length, d0, d1] = bytes;
        Self {
            cylinder: u16::from_be_bytes([c0, c1]),
            head: u16::from_be_bytes([h0, h1]),
            record,
            key_length,
            data_length: u16::from_be_bytes([d0, d1]),
        }
    }

    /// Returns the bytes of the field.
    pub fn to_bytes(self) -> [u8; COUNT_LENGTH] {
        let ([c0, c1], [h0, h1]) = (self.cylinder.to_be_bytes(), self.head.to_be_bytes());
        let [d0, d1] = self.data_length.to_be_bytes();
        [c0, c1, h0, h1, self.record, self.key_length, d0, d1]
    }

    /// Returns the number of bytes in the key and in the data together.
    pub fn body_length(self) -> usize {
        usize::from(self.key_length) + usize::from(self.data_length)
    }
}

/// Returns the number of bytes that a track uses, which includes the end of the track. If the
/// track has no end, this is the size of the image.
///
/// - `image`: the image of the track.
pub fn used_length(image: &[u8]) -> usize {
    let mut position = HOME_LENGTH;
    while let Some(bytes) = image.get(position..).and_then(<[u8]>::first_chunk) {
        position += COUNT_LENGTH;
        if *bytes == END_OF_TRACK {
            return position;
        }
        position += Count::from_bytes(*bytes).body_length();
    }
    image.len()
}

/// A record on a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    /// The count field.
    pub count: Count,
    /// The key. It is empty if the record has no key.
    pub key: &'a [u8],
    /// The data.
    pub data: &'a [u8],
}

/// Returns the records of a track. The first one is record zero. The sequence stops at a record
/// that is not complete.
///
/// - `image`: the image of the track.
pub fn records(image: &[u8]) -> impl Iterator<Item = Record<'_>> {
    let mut rest = image.get(HOME_LENGTH..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (bytes, after) =
            rest.split_first_chunk().filter(|(bytes, _)| **bytes != END_OF_TRACK)?;
        let count = Count::from_bytes(*bytes);
        let (body, after) = after.split_at_checked(count.body_length())?;
        let (key, data) = body.split_at(count.key_length.into());
        rest = after;
        Some(Record { count, key, data })
    })
}

/// Makes the image of a new track.
pub struct TrackBuilder {
    image: Vec<u8>,
    cylinder: u16,
    head: u16,
    next_record: u8,
}

impl TrackBuilder {
    /// Starts a track. It contains only the usual record zero, which has eight zeros.
    ///
    /// - `cylinder`: the cylinder.
    /// - `head`: the head.
    pub fn new(cylinder: u16, head: u16) -> Self {
        let image = home_address(cylinder.into(), head.into()).to_vec();
        let mut track = Self { image, cylinder, head, next_record: 0 };
        track.record(&[], &[0; 8]);
        track
    }

    /// Adds a record. Its number is that of the record before it, plus one.
    ///
    /// - `key`: the key.
    /// - `data`: the data.
    pub fn record(&mut self, key: &[u8], data: &[u8]) -> &mut Self {
        let count = Count {
            cylinder: self.cylinder,
            head: self.head,
            record: self.next_record,
            key_length: key.len().try_into().expect("a key has 255 bytes or less"),
            data_length: data.len().try_into().expect("the data have 65535 bytes or less"),
        };
        self.next_record += 1;
        for part in [&count.to_bytes()[..], key, data] {
            self.image.extend_from_slice(part);
        }
        self
    }

    /// Ends the track, and returns its image.
    ///
    /// - `size`: the number of bytes in the image.
    pub fn finish(self, size: usize) -> Vec<u8> {
        let mut image = self.end();
        assert!(image.len() <= size, "the records are too long for the track");
        image.resize(size, 0);
        image
    }

    /// Ends the track, and returns its image without the bytes after the end.
    pub fn end(mut self) -> Vec<u8> {
        self.image.extend_from_slice(&END_OF_TRACK);
        self.image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_contains_its_records() {
        let mut track = TrackBuilder::new(0x0102, 3);
        track.record(b"key", b"data");
        let image = track.finish(512);
        assert_eq!(image[..5], [0, 1, 2, 0, 3]);
        let count = Count::from_bytes(*image[21..].first_chunk().unwrap());
        assert_eq!((count.record, count.key_length, count.data_length), (1, 3, 4));
        assert_eq!((count.cylinder, count.head), (0x0102, 3));
        assert_eq!(image[29..36], *b"keydata");
        assert_eq!(image[36..44], END_OF_TRACK);
        assert_eq!(used_length(&image), 44);
        let found: Vec<_> = records(&image).map(|record| (record.key, record.data)).collect();
        assert_eq!(found, [(&b""[..], &[0; 8][..]), (b"key", b"data")]);
        // The data of the last record are not complete.
        assert_eq!(records(&image[..35]).count(), 1);
    }

    #[test]
    fn a_track_without_an_end_uses_all_bytes() {
        assert_eq!(used_length(&[0; 512]), 512);
        assert_eq!(used_length(&[0x7F; 64]), 64);
    }
}
