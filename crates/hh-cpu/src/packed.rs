// SPDX-License-Identifier: QPL-1.0
// DECIMAL.C    (C) Copyright Roger Bowler, 1991-2012
//              (C) and others 2013-2022
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from decimal.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Packed decimal numbers.
//!
//! Each byte contains two digits. The last half byte contains the sign.

use crate::program::{ProgramCode, Trap};

/// The signs of a number that is zero or more.
pub const PLUS_SIGNS: [u8; 4] = [0x0A, 0x0C, 0x0E, 0x0F];
/// The signs of a number that is less than zero.
pub const MINUS_SIGNS: [u8; 2] = [0x0B, 0x0D];
/// The sign that the CPU writes for a number that is zero or more.
pub const PLUS: u8 = 0x0C;
/// The sign that the CPU writes for a number that is less than zero.
const MINUS: u8 = 0x0D;

/// Changes a packed decimal number into an integer. A digit or a sign that is not
/// valid causes a data exception.
///
/// - `packed`: the number, 1 to 16 bytes.
pub fn to_integer(packed: &[u8]) -> Result<i128, Trap> {
    let digits = packed.iter().flat_map(|byte| [byte >> 4, byte & 0x0F]);
    let (count, mut magnitude) = (2 * packed.len() - 1, 0i128);
    for digit in digits.take(count) {
        if digit > 9 {
            return Err(ProgramCode::DATA.into());
        }
        magnitude = magnitude * 10 + i128::from(digit);
    }
    match packed[packed.len() - 1] & 0x0F {
        sign if PLUS_SIGNS.contains(&sign) => Ok(magnitude),
        sign if MINUS_SIGNS.contains(&sign) => Ok(-magnitude),
        _ => Err(ProgramCode::DATA.into()),
    }
}

/// Changes an integer into a packed decimal number.
///
/// - `value`: the integer.
/// - `packed`: receives the number, with zeros on the left. It loses digits on the
///   left if they do not fit.
pub fn from_integer(value: i128, packed: &mut [u8]) {
    let mut magnitude = value.unsigned_abs();
    let mut next_digit = || {
        let digit = (magnitude % 10) as u8;
        magnitude /= 10;
        digit
    };
    let mut low = if value < 0 { MINUS } else { PLUS };
    for byte in packed.iter_mut().rev() {
        *byte = next_digit() << 4 | low;
        low = next_digit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_value() {
        for value in [0, 1, -1, 1234, i128::from(i64::MAX), i128::from(i64::MIN)] {
            let mut packed = [0xFF; 16];
            from_integer(value, &mut packed);
            assert_eq!(to_integer(&packed), Ok(value));
        }
        let mut packed = [0; 3];
        from_integer(-1234, &mut packed);
        assert_eq!(packed, [0x01, 0x23, 0x4D]);
    }

    #[test]
    fn signs_and_invalid_data() {
        for (sign, value) in [(0xA, 5), (0xB, -5), (0xC, 5), (0xD, -5), (0xE, 5), (0xF, 5)] {
            assert_eq!(to_integer(&[0x50 | sign]), Ok(value));
        }
        for packed in [[0x00, 0x59], [0xA0, 0x0C], [0x0A, 0x0C]] {
            assert_eq!(to_integer(&packed), Err(ProgramCode::DATA.into()));
        }
    }
}
