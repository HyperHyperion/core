// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Translation of long operands.
//!
//! This version does not contain the Unicode instructions of the feature. Each of

//! The Unicode encodings, and the conversion from one encoding to another.
//!
//! The functions operate on buffers, and do not use the CPU.

/// The number of code units that [`convert`] examines together. The compiler makes
/// vector instructions for a group.
const GROUP: usize = 16;

/// A character that [`Encoding::decode`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Character {
    /// The number of the character.
    pub value: u32,
    /// True if the character has the form for numbers above `0xFFFF`. An incorrect
    /// character can have this form and a smaller number.
    pub is_supplementary: bool,
}

impl Character {
    /// Makes a character whose number agrees with its form.
    ///
    /// - `value`: the number of the character.
    fn new(value: u32) -> Self {
        Self { value, is_supplementary: value > 0xFFFF }
    }
}

/// The reason why a conversion stopped. The numbers are the condition codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stop {
    /// The source ends in the middle of a character.
    Incomplete = 0,
    /// The target does not have sufficient space for the next character.
    Full = 1,
    /// The source contains a character that is not valid.
    Invalid = 2,
}

/// A Unicode encoding. The high byte of a code unit is first.
pub trait Encoding: 'static {
    /// The number of bytes in a code unit.
    const UNIT: usize;

    /// Decodes the first character of a buffer. It returns the character and its
    /// length in bytes.
    ///
    /// - `bytes`: the buffer, with one code unit or more.
    /// - `is_strict`: true to examine the character in full. If it is false, an
    ///   incorrect character can give an incorrect result.
    fn decode(bytes: &[u8], is_strict: bool) -> Result<(Character, usize), Stop>;

    /// Encodes a character. It returns the length in bytes.
    ///
    /// - `character`: the character.
    /// - `into`: receives the bytes.
    fn encode(character: Character, into: &mut [u8; 4]) -> usize;

    /// Returns true if a number is a full character, in one code unit. It must not
    /// have a branch, or the conversion is slow.
    ///
    /// - `value`: the number.
    fn is_one_unit(value: u32) -> bool;

    /// Reads a code unit.
    ///
    /// - `bytes`: the bytes of the code unit.
    fn read_unit(bytes: &[u8]) -> u32;

    /// Writes a code unit.
    ///
    /// - `value`: the code unit.
    /// - `bytes`: receives the bytes of the code unit.
    fn write_unit(value: u32, bytes: &mut [u8]);
}

/// Returns true if a number is a high surrogate. This is the first half of a UTF-16
/// character that has two code units. The CPU accepts a low surrogate as a
/// character.
///
/// - `value`: the number.
#[inline(always)]
fn is_high_surrogate(value: u32) -> bool {
    value & 0xFFFF_FC00 == 0xD800
}

/// Code units of 8 bits.
#[derive(Clone, Copy, Debug)]
pub struct Utf8;

impl Encoding for Utf8 {
    const UNIT: usize = 1;

    fn decode(bytes: &[u8], is_strict: bool) -> Result<(Character, usize), Stop> {
        let first = bytes[0];
        // The smallest number tells if a shorter form exists for the character.
        let (length, smallest) = match first {
            0x00..=0x7F => return Ok((Character::new(first.into()), 1)),
            0xC0 | 0xC1 | 0xF5..=0xF7 if is_strict => return Err(Stop::Invalid),
            0xC0..=0xDF => (2, 0x80),
            0xE0..=0xEF => (3, 0x800),
            0xF0..=0xF7 => (4, 0x1_0000),
            _ => return Err(Stop::Invalid),
        };
        let others = bytes.get(1..length).ok_or(Stop::Incomplete)?;
        let start = u32::from(first) & (0x7F >> length);
        let value = others.iter().fold(start, |value, byte| value << 6 | u32::from(byte & 0x3F));
        let is_valid = || {
            others.iter().all(|byte| byte & 0xC0 == 0x80)
                && value >= smallest
                && char::from_u32(value).is_some()
        };
        if is_strict && !is_valid() {
            return Err(Stop::Invalid);
        }
        Ok((Character { value, is_supplementary: length == 4 }, length))
    }

    fn encode(character: Character, into: &mut [u8; 4]) -> usize {
        let value = character.value;
        let (length, prefix) = match value {
            0..=0x7F => (1, 0),
            0x80..=0x7FF => (2, 0xC0),
            0x800..=0xFFFF => (3, 0xE0),
            _ => (4, 0xF0),
        };
        for (index, byte) in into[..length].iter_mut().enumerate() {
            let bits = (value >> (6 * (length - 1 - index))) as u8;
            *byte = if index == 0 { prefix | bits } else { 0x80 | bits & 0x3F };
        }
        length
    }

    #[inline(always)]
    fn is_one_unit(value: u32) -> bool {
        value < 0x80
    }

    #[inline(always)]
    fn read_unit(bytes: &[u8]) -> u32 {
        bytes[0].into()
    }

    #[inline(always)]
    fn write_unit(value: u32, bytes: &mut [u8]) {
        bytes[0] = value as u8;
    }
}

/// Code units of 16 bits.
#[derive(Clone, Copy, Debug)]
pub struct Utf16;

impl Encoding for Utf16 {
    const UNIT: usize = 2;

    fn decode(bytes: &[u8], is_strict: bool) -> Result<(Character, usize), Stop> {
        let high = Self::read_unit(bytes);
        if !is_high_surrogate(high) {
            return Ok((Character::new(high), 2));
        }
        let low = Self::read_unit(bytes.get(2..4).ok_or(Stop::Incomplete)?);
        if is_strict && low & 0xFC00 != 0xDC00 {
            return Err(Stop::Invalid);
        }
        Ok((Character::new(0x1_0000 + ((high & 0x3FF) << 10 | low & 0x3FF)), 4))
    }

    fn encode(character: Character, into: &mut [u8; 4]) -> usize {
        let value = character.value;
        if !character.is_supplementary {
            Self::write_unit(value, into);
            return 2;
        }
        let offset = value.wrapping_sub(0x1_0000);
        Self::write_unit(0xD800 | offset >> 10 & 0x3FF, into);
        Self::write_unit(0xDC00 | offset & 0x3FF, &mut into[2..]);
        4
    }

    #[inline(always)]
    fn is_one_unit(value: u32) -> bool {
        (value < 0x1_0000) & !is_high_surrogate(value)
    }

    #[inline(always)]
    fn read_unit(bytes: &[u8]) -> u32 {
        u16::from_be_bytes([bytes[0], bytes[1]]).into()
    }

    #[inline(always)]
    fn write_unit(value: u32, bytes: &mut [u8]) {
        bytes[..2].copy_from_slice(&(value as u16).to_be_bytes());
    }
}

/// Code units of 32 bits. Each character has one code unit.
#[derive(Clone, Copy, Debug)]
pub struct Utf32;

impl Encoding for Utf32 {
    const UNIT: usize = 4;

    fn decode(bytes: &[u8], _is_strict: bool) -> Result<(Character, usize), Stop> {
        let value = Self::read_unit(bytes);
        if Self::is_one_unit(value) { Ok((Character::new(value), 4)) } else { Err(Stop::Invalid) }
    }

    fn encode(character: Character, into: &mut [u8; 4]) -> usize {
        Self::write_unit(character.value, into);
        4
    }

    #[inline(always)]
    fn is_one_unit(value: u32) -> bool {
        (value < 0x11_0000) & !is_high_surrogate(value)
    }

    #[inline(always)]
    fn read_unit(bytes: &[u8]) -> u32 {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }

    #[inline(always)]
    fn write_unit(value: u32, bytes: &mut [u8]) {
        bytes[..4].copy_from_slice(&value.to_be_bytes());
    }
}

/// Returns the largest number of target bytes that one source byte can become. The
/// result is a full number.
///
/// - `S`, `T`: the encodings of the source and the target.
pub const fn expansion<S: Encoding, T: Encoding>() -> usize {
    // A UTF-8 character with two bytes or more becomes two code units of 16 bits or
    // less. A UTF-16 code unit becomes three bytes of UTF-8 or less.
    match (S::UNIT, T::UNIT) {
        (1, 4) => 4,
        (4, _) => 1,
        _ => 2,
    }
}

/// The result of [`convert`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conversion {
    /// The number of source bytes in the characters that it converted.
    pub read: usize,
    /// The number of bytes that it wrote to the target.
    pub written: usize,
    /// The reason why it stopped, or `None` at the end of the source.
    pub stop: Option<Stop>,
}

/// Converts characters from one encoding to another.
///
/// - `S`, `T`: the encodings of the source and the target.
/// - `source`: the characters.
/// - `target`: receives the characters.
/// - `is_strict`: true to examine each character in full.
pub fn convert<S: Encoding, T: Encoding>(
    source: &[u8],
    target: &mut [u8],
    is_strict: bool,
) -> Conversion {
    let (mut read, mut written) = (0, 0);
    // The start of the next group. After a group with a special character, convert
    // one character at a time up to this position.
    let mut next_group = 0;
    let stop = loop {
        if read == source.len() {
            break None;
        }
        if source.len() - read < S::UNIT {
            break Some(Stop::Incomplete);
        }
        if target.len() - written < T::UNIT {
            break Some(Stop::Full);
        }
        if read >= next_group {
            if convert_group::<S, T>(&source[read..], &mut target[written..]) {
                read += GROUP * S::UNIT;
                written += GROUP * T::UNIT;
                continue;
            }
            next_group = read + GROUP * S::UNIT;
        }
        let (character, length) = match S::decode(&source[read..], is_strict) {
            Ok(result) => result,
            Err(stop) => break Some(stop),
        };
        let mut bytes = [0; 4];
        let size = T::encode(character, &mut bytes);
        let result = &bytes[..size];
        let Some(space) = target[written..].get_mut(..result.len()) else {
            break Some(Stop::Full);
        };
        space.copy_from_slice(result);
        read += length;
        written += result.len();
    };
    Conversion { read, written, stop }
}

/// Converts a group of characters, if each of them has one code unit in the two
/// encodings. If not, it returns false and changes nothing.
///
/// - `S`, `T`: the encodings of the source and the target.
/// - `source`: the characters.
/// - `target`: receives the characters.
#[inline(always)]
fn convert_group<S: Encoding, T: Encoding>(source: &[u8], target: &mut [u8]) -> bool {
    let (Some(source), Some(target)) =
        (source.get(..GROUP * S::UNIT), target.get_mut(..GROUP * T::UNIT))
    else {
        return false;
    };
    let mut values = [0; GROUP];
    for (value, unit) in values.iter_mut().zip(source.chunks_exact(S::UNIT)) {
        *value = S::read_unit(unit);
    }
    if !values.iter().fold(true, |all, &v| all & S::is_one_unit(v) & T::is_one_unit(v)) {
        return false;
    }
    for (&value, unit) in values.iter().zip(target.chunks_exact_mut(T::UNIT)) {
        T::write_unit(value, unit);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text with characters of each length.
    const TEXT: &str = "A plain text with more than 16 characters, é ß ж, 漢字, €, 😀 and 𐐷. \
                        Then a second plain part with many more characters.";

    /// Encodes the text with the standard library.
    fn expected(unit: usize) -> Vec<u8> {
        match unit {
            1 => TEXT.bytes().collect(),
            2 => TEXT.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            _ => TEXT.chars().flat_map(|c| u32::from(c).to_be_bytes()).collect(),
        }
    }

    /// Converts the text, and then examines each position where the source or the
    /// target can end.
    fn check<S: Encoding, T: Encoding>() {
        let (source, correct) = (expected(S::UNIT), expected(T::UNIT));
        let mut target = vec![0; correct.len()];
        let full = convert::<S, T>(&source, &mut target, true);
        assert_eq!(full, Conversion { read: source.len(), written: correct.len(), stop: None });
        assert_eq!(target, correct);
        for length in 0..source.len() {
            let part = convert::<S, T>(&source[..length], &mut target, true);
            let stop = (part.read < length).then_some(Stop::Incomplete);
            assert!(part.stop == stop && length - part.read < 4);
        }
        for length in 0..correct.len() {
            let part = convert::<S, T>(&source, &mut target[..length], true);
            assert!(part.stop == Some(Stop::Full) && length - part.written < 4);
        }
    }

    #[test]
    fn conversions_agree_with_the_standard_library() {
        check::<Utf8, Utf16>();
        check::<Utf8, Utf32>();
        check::<Utf16, Utf8>();
        check::<Utf16, Utf32>();
        check::<Utf32, Utf8>();
        check::<Utf32, Utf16>();
    }

    #[test]
    fn strict_utf8_agrees_with_the_standard_library() {
        // These bytes are at the limits of the permitted ranges.
        let limits = [0x00, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xFF];
        for first in 0x80..=0xFF {
            for bytes in limits.iter().flat_map(|&a| limits.map(|b| [first, a, b, 0x80])) {
                let text = (2..=4).find_map(|length| std::str::from_utf8(&bytes[..length]).ok());
                let correct = text.and_then(|text| text.chars().next());
                let result = Utf8::decode(&bytes, true).ok().map(|(c, _)| c.value);
                assert_eq!(result, correct.map(u32::from), "{bytes:02X?}");
            }
        }
    }

    #[test]
    fn surrogates() {
        let pair = [0xD8, 0x00, 0x00, 0x41];
        assert_eq!(Utf16::decode(&pair, true), Err(Stop::Invalid));
        assert_eq!(Utf16::decode(&pair, false), Ok((Character::new(0x1_0041), 4)));
        assert_eq!(Utf32::decode(&[0, 0, 0xDB, 0xFF], true), Err(Stop::Invalid));
        assert_eq!(Utf32::decode(&[0, 0, 0xDC, 0x00], true), Ok((Character::new(0xDC00), 4)));
        assert_eq!(Utf32::decode(&[0, 0x11, 0, 0], true), Err(Stop::Invalid));
        // A form that is too long for its number becomes two surrogates.
        let mut bytes = [0; 4];
        let (character, _) = Utf8::decode(&[0xF0, 0x80, 0x80, 0x80], false).unwrap();
        assert_eq!((Utf16::encode(character, &mut bytes), bytes), (4, [0xDB, 0xC0, 0xDC, 0]));
    }
}
