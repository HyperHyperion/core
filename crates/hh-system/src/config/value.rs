// SPDX-License-Identifier: QPL-1.0
// CONFIG.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2023
// HSCCMD.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright TurboHercules SAS, 2011
//              (C) and others 2013-2023
// Translated to Rust from config.c and hsccmd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The values in a configuration.
//!
//! Each value has one text, which is the same in all formats. [`FromStr`] reads the text, and
//! [`fmt::Display`] writes it.

use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;

/// The largest number of channel sets.
const CHANNEL_SETS: u8 = 4;

/// The letters after the size of a storage, and their factors as powers of two.
const SIZE_LETTERS: [(char, u32); 7] =
    [('E', 60), ('P', 50), ('T', 40), ('G', 30), ('M', 20), ('K', 10), ('B', 0)];

/// The size of a storage, such as `16M`. Without a letter, the number is in megabytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageSize(pub u64);

impl FromStr for StorageSize {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (digits, letter) = match text.char_indices().next_back() {
            Some((end, letter)) if !letter.is_ascii_digit() => {
                (&text[..end], letter.to_ascii_uppercase())
            }
            _ => (text, 'M'),
        };
        SIZE_LETTERS
            .iter()
            .find(|(known, _)| *known == letter)
            .and_then(|(_, power)| unsigned(digits)?.checked_mul(1 << power))
            .map(Self)
            .ok_or_else(|| format!("\"{text}\" is not a storage size, such as 16M"))
    }
}

impl fmt::Display for StorageSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let exact = SIZE_LETTERS.iter().find(|(_, power)| self.0.trailing_zeros() >= *power);
        match exact {
            Some((letter, power)) if self.0 != 0 => write!(f, "{}{letter}", self.0 >> power),
            _ => f.write_str("0"),
        }
    }
}

/// A hexadecimal number with a maximum number of digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hexadecimal<const DIGITS: usize>(pub u32);

impl<const DIGITS: usize> FromStr for Hexadecimal<DIGITS> {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        hexadecimal(text)
            .filter(|_| text.len() <= DIGITS)
            .map(Self)
            .ok_or_else(|| format!("\"{text}\" is not a number with {DIGITS} hexadecimal digits"))
    }
}

impl<const DIGITS: usize> fmt::Display for Hexadecimal<DIGITS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:0DIGITS$X}", self.0)
    }
}

/// A name that the guest can read. It contains only digits and uppercase letters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name<const LENGTH: usize>(pub String);

impl<const LENGTH: usize> FromStr for Name<LENGTH> {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_correct = (1..=LENGTH).contains(&text.len())
            && text.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        is_correct.then(|| Self(text.to_owned())).ok_or_else(|| {
            format!("\"{text}\" is not a name with digits and up to {LENGTH} uppercase letters")
        })
    }
}

impl<const LENGTH: usize> fmt::Display for Name<LENGTH> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The number of the logical partition of the guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionNumber {
    /// The guest uses the full machine.
    Basic,
    /// A number with one digit. The identification of a CPU also has the CPU address.
    Short(u8),
    /// A number with two digits. The identification of a CPU has no CPU address.
    Long(u8),
}

impl FromStr for PartitionNumber {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.eq_ignore_ascii_case("basic") {
            return Ok(Self::Basic);
        }
        match (hexadecimal(text), text.len()) {
            (Some(number @ 1..), 1) => Ok(Self::Short(number as u8)),
            // Hyperion permits partition 16 as an exception, with the short form.
            (Some(16), 2) => Ok(Self::Short(16)),
            (Some(number), 1 | 2) => Ok(Self::Long(number as u8)),
            _ => Err(format!("\"{text}\" is not BASIC, 1 to F, or 00 to FF")),
        }
    }
}

impl fmt::Display for PartitionNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Basic => f.write_str("BASIC"),
            Self::Short(number) => write!(f, "{number:X}"),
            Self::Long(number) => write!(f, "{number:02X}"),
        }
    }
}

/// The difference between the time of day of the guest and that of the host, such as `+0200`. The
/// number is in minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeZone(pub i32);

impl FromStr for TimeZone {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let read = || {
            let digits = text.strip_prefix(['+', '-']).filter(|digits| digits.len() == 4)?;
            let number = i32::try_from(unsigned(digits)?).ok()?;
            let (hours, minutes) = (number / 100, number % 100);
            let minutes = (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)?;
            Some(Self(if text.starts_with('-') { -minutes } else { minutes }))
        };
        read().ok_or_else(|| format!("\"{text}\" is not a time difference, such as +0200"))
    }
}

impl fmt::Display for TimeZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let minutes = self.0.unsigned_abs();
        write!(f, "{sign}{:02}{:02}", minutes / 60, minutes % 60)
    }
}

/// The numbers of one or more devices that have the same properties.
///
/// The text can be one number (`0200`), a range (`0200-020F`), a number and a decimal count
/// (`0200.16`), or a list of these with commas. The number of the channel set can be before it
/// (`1:0200`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceNumbers {
    /// The channel set.
    pub channel_set: u8,
    /// The ranges. They do not have a number that is the same.
    pub ranges: Vec<RangeInclusive<u16>>,
}

impl DeviceNumbers {
    /// Returns each device number.
    pub fn iter(&self) -> impl Iterator<Item = u16> {
        self.ranges.iter().cloned().flatten()
    }

    /// Returns the first number and the number of devices, if the devices are one range.
    pub(super) fn single_range(&self) -> Option<(u16, u32)> {
        let [range] = self.ranges.as_slice() else { return None };
        Some((*range.start(), u32::from(range.end() - range.start()) + 1))
    }

    /// Gives the devices a count.
    ///
    /// - `count`: the number of devices. The text must have only the first number.
    pub(super) fn with_count(mut self, count: u32) -> Result<Self, String> {
        match (self.single_range(), self.ranges.first_mut()) {
            (Some((first, 1)), Some(range)) => *range = counted(first, count)?,
            _ => return Err(format!("{self} already has more than one number")),
        }
        self.examine()
    }

    /// Makes sure that the numbers are on one channel, and that each number occurs one time.
    fn examine(self) -> Result<Self, String> {
        let channel = self.ranges.first().map(|range| range.start() >> 8);
        for (position, range) in self.ranges.iter().enumerate() {
            let (first, last) = (*range.start(), *range.end());
            if first > last {
                return Err(format!("the range {first:04X}-{last:04X} is not correct"));
            }
            if Some(first >> 8) != channel || Some(last >> 8) != channel {
                return Err(format!("the devices of {self} are not on one channel"));
            }
            let before = &self.ranges[..position];
            if before.iter().any(|other| first <= *other.end() && last >= *other.start()) {
                return Err(format!("{self} has a device number more than one time"));
            }
        }
        Ok(self)
    }
}

impl FromStr for DeviceNumbers {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wrong = || format!("\"{text}\" is not a device number, such as 0200 or 0200-020F");
        let (channel_set, numbers) = match text.split_once(':') {
            Some((set, numbers)) => {
                let set = unsigned(set).and_then(|set| u8::try_from(set).ok());
                (set.filter(|set| *set < CHANNEL_SETS).ok_or_else(wrong)?, numbers)
            }
            None => (0, text),
        };
        let number = |digits: &str| {
            hexadecimal(digits).and_then(|number| u16::try_from(number).ok()).ok_or_else(wrong)
        };
        let mut ranges = Vec::new();
        for part in numbers.split(',') {
            ranges.push(if let Some((first, last)) = part.split_once('-') {
                number(first)?..=number(last)?
            } else if let Some((first, count)) = part.split_once('.') {
                let count = unsigned(count).and_then(|count| count.try_into().ok());
                counted(number(first)?, count.ok_or_else(wrong)?)?
            } else {
                number(part)?..=number(part)?
            });
        }
        Self { channel_set, ranges }.examine()
    }
}

impl fmt::Display for DeviceNumbers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.channel_set != 0 {
            write!(f, "{}:", self.channel_set)?;
        }
        for (position, range) in self.ranges.iter().enumerate() {
            if position != 0 {
                f.write_str(",")?;
            }
            write!(f, "{:04X}", range.start())?;
            if range.start() != range.end() {
                write!(f, "-{:04X}", range.end())?;
            }
        }
        Ok(())
    }
}

/// Makes a range of device numbers.
///
/// - `first`: the first number.
/// - `count`: the number of devices.
fn counted(first: u16, count: u32) -> Result<RangeInclusive<u16>, String> {
    let more = count.checked_sub(1).and_then(|more| u16::try_from(more).ok());
    let last = more.and_then(|more| first.checked_add(more));
    last.map(|last| first..=last)
        .ok_or_else(|| format!("{first:04X} cannot be the first of {count} devices"))
}

/// Reads a decimal number. Unlike [`str::parse`], it does not accept a sign.
///
/// - `digits`: the digits.
fn unsigned(digits: &str) -> Option<u64> {
    digits.bytes().all(|byte| byte.is_ascii_digit()).then(|| digits.parse().ok())?
}

/// Reads a hexadecimal number without a sign.
///
/// - `digits`: the digits.
fn hexadecimal(digits: &str) -> Option<u32> {
    let is_correct = digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_correct.then(|| u32::from_str_radix(digits, 16).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a text and writes the value again.
    ///
    /// - `text`: the text.
    fn again<T: FromStr + fmt::Display>(text: &str) -> Option<String> {
        text.parse::<T>().ok().map(|value| value.to_string())
    }

    #[test]
    fn a_storage_size_can_have_a_letter() {
        assert_eq!("16".parse(), Ok(StorageSize(16 << 20)));
        for (text, result) in [
            ("2048k", Some("2M")),
            ("4096B", Some("4K")),
            ("0", Some("0")),
            ("15E", Some("15E")),
            ("16E", None),
            ("-1", None),
            ("M", None),
            ("1X", None),
        ] {
            assert_eq!(again::<StorageSize>(text).as_deref(), result, "{text}");
        }
    }

    #[test]
    fn numbers_and_names_have_a_length() {
        assert_eq!(again::<Hexadecimal<6>>("2a3").as_deref(), Some("0002A3"));
        assert_eq!(again::<Hexadecimal<4>>("12345"), None);
        assert_eq!(again::<Hexadecimal<4>>("+123"), None);
        assert_eq!(again::<Name<4>>("ZZ01").as_deref(), Some("ZZ01"));
        assert_eq!(again::<Name<4>>("zz"), None);
        assert_eq!(again::<Name<4>>("ABCDE"), None);
    }

    #[test]
    fn a_partition_has_a_short_or_a_long_number() {
        for (text, result) in [
            ("basic", Some("BASIC")),
            ("a", Some("A")),
            ("0A", Some("0A")),
            ("10", Some("10")),
            ("0", Some("00")),
            ("100", None),
        ] {
            assert_eq!(again::<PartitionNumber>(text).as_deref(), result, "{text}");
        }
        assert_eq!("10".parse(), Ok(PartitionNumber::Short(16)));
    }

    #[test]
    fn a_time_zone_has_a_sign() {
        assert_eq!("-0530".parse(), Ok(TimeZone(-330)));
        assert_eq!(again::<TimeZone>("+0200").as_deref(), Some("+0200"));
        assert_eq!(again::<TimeZone>("0200"), None);
        assert_eq!(again::<TimeZone>("+0060"), None);
    }

    #[test]
    fn device_numbers_can_be_ranges() {
        for (text, result) in [
            ("200", Some("0200")),
            ("1:200-20f", Some("1:0200-020F")),
            ("0200.16,0280", Some("0200-020F,0280")),
            ("200,201", Some("0200,0201")),
            ("200,300", None),
            ("200.12,20a", None),
            ("2FF.2", None),
            ("200.0", None),
            ("210-200", None),
            ("4:200", None),
            ("12345", None),
            ("", None),
        ] {
            assert_eq!(again::<DeviceNumbers>(text).as_deref(), result, "{text}");
        }
        let numbers: DeviceNumbers = "200.2,20F".parse().unwrap();
        assert_eq!(numbers.iter().collect::<Vec<_>>(), [0x200, 0x201, 0x20F]);
    }
}
