// SPDX-License-Identifier: QPL-1.0
// HSCMISC.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// HSCCMD.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright TurboHercules SAS, 2011
//              (C) and others 2013-2023
// Translated to Rust from hscmisc.c and hsccmd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The operands of operator commands.

use crate::{hex_bytes, without_comment};

/// The number of bytes that a display shows if the operand has no length.
const DEFAULT_LENGTH: u64 = 0x40;
/// The largest number of bytes that one command can change.
const MAX_CHANGE: usize = 32;

/// The operand of a command that shows or changes main storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageOperand {
    /// Show a range: `address`, `address.length` or `address-address`.
    Display {
        /// The address of the first byte.
        start: u64,
        /// The address of the last byte.
        end: u64,
    },
    /// Change the bytes at an address: `address=digits`.
    Change {
        /// The address of the first byte.
        start: u64,
        /// The new bytes.
        data: Vec<u8>,
    },
}

impl StorageOperand {
    /// Reads an operand. Returns `None` if it is not correct.
    ///
    /// - `text`: the operand. It can contain spaces and a comment.
    pub fn parse(text: &str) -> Option<Self> {
        let text: String = without_comment(text).split_whitespace().collect();
        let Some(position) = text.find(['=', '.', '-']) else {
            let start = address(&text)?;
            return Some(Self::Display { start, end: start.saturating_add(DEFAULT_LENGTH - 1) });
        };
        let start = address(&text[..position])?;
        let value = &text[position + 1..];
        if text[position..].starts_with('=') {
            let data = hex_bytes(value).filter(|data| (1..=MAX_CHANGE).contains(&data.len()))?;
            return Some(Self::Change { start, data });
        }
        let end = if text[position..].starts_with('.') {
            start.checked_add(address(value)?.checked_sub(1)?)?
        } else {
            address(value)?
        };
        (end >= start).then_some(Self::Display { start, end })
    }
}

/// Reads a hexadecimal number. It can start with `0x`.
///
/// - `text`: the number.
pub fn address(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    u64::from_str_radix(digits, 16).ok()
}

/// Reads a storage size, such as `2`, `64k` or `3G`. Without a letter, the unit
/// is one megabyte. The result is a multiple of 4096 bytes.
///
/// - `text`: the size.
pub fn storage_size(text: &str) -> Option<u64> {
    let (number, unit) = match text.char_indices().last()? {
        (_, '0'..='9') => (text, 'M'),
        (position, letter) => (&text[..position], letter.to_ascii_uppercase()),
    };
    let shift = match unit {
        'B' => 0,
        'K' => 10,
        'M' => 20,
        'G' => 30,
        'T' => 40,
        'P' => 50,
        'E' => 60,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(1 << shift)?.checked_next_multiple_of(4096)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_storage_operands() {
        let display = |start, end| Some(StorageOperand::Display { start, end });
        assert_eq!(StorageOperand::parse("88.4"), display(0x88, 0x8B));
        assert_eq!(StorageOperand::parse(" 900 - 90f # text"), display(0x900, 0x90F));
        assert_eq!(StorageOperand::parse("1000"), display(0x1000, 0x103F));
        let change = StorageOperand::Change { start: 0x1A0, data: vec![0x0A, 0xBC] };
        assert_eq!(StorageOperand::parse("1a0=0A bc"), Some(change));
        for wrong in ["", "x", "10=1", "10=", "10.0", "20-10", "10=xy"] {
            assert_eq!(StorageOperand::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn reads_storage_sizes() {
        for (text, expected) in [
            ("2", Some(2 << 20)),
            ("64k", Some(64 << 10)),
            ("3g", Some(3 << 30)),
            ("1B", Some(4096)),
            ("16E", None),
            ("-1", None),
            ("k", None),
        ] {
            assert_eq!(storage_size(text), expected, "{text}");
        }
    }
}
