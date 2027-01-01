// SPDX-License-Identifier: QPL-1.0
// DECIMAL.C    (C) Copyright Roger Bowler, 1991-2012
//              (C) and others 2013-2022
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from decimal.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Packed decimal numbers.
//!
//! Each byte contains two digits. The last half byte contains the sign.
//!
//! The functions of this module process all digits of a number together, in one
//! integer with four bits for each digit. A loop that processes one digit at a time
//! is 5 to 20 times slower.

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Neg, Rem, Sub};

use crate::float::wide::{self, Wide};
use crate::program::{ProgramCode, Trap};

/// The signs of a number that is zero or more.
pub const PLUS_SIGNS: [u8; 4] = [0x0A, 0x0C, 0x0E, 0x0F];
/// The signs of a number that is less than zero.
pub const MINUS_SIGNS: [u8; 2] = [0x0B, 0x0D];
/// The sign that the CPU writes for a number that is zero or more.
pub const PLUS: u8 = 0x0C;
/// The sign that the CPU writes for a number that is less than zero.
pub const MINUS: u8 = 0x0D;

/// The maximum number of bytes in a number.
pub const MAXIMUM_LENGTH: usize = 16;
/// The maximum number of digits in a number.
pub const MAXIMUM_DIGITS: u32 = 31;

/// The number 1 in each digit.
const ONES: u128 = u128::MAX / 15;
/// The number 6 in each digit, except the first of the 32 digits. The sum of this number
/// and a digit has a carry into the next digit if the digit is more than 9.
const SIXES: u128 = (ONES * 6) >> 4;
/// The bits that receive a carry from the digit on the right.
const CARRIES: u128 = ONES << 4;
/// 10 to the power of 16: one more than the largest number of 16 digits.
const SIXTEEN_DIGITS: u128 = 10_000_000_000_000_000;
/// One more than the largest number of 32 digits.
const THIRTY_TWO_DIGITS: u128 = SIXTEEN_DIGITS * SIXTEEN_DIGITS;
/// The number 1 in each byte.
const BYTES: u128 = u128::MAX / 0xFF;

/// A packed decimal number.
///
/// Zero can have a minus sign. A comparison does not find a difference between the two
/// zeros.
#[derive(Clone, Copy, Debug)]
pub struct Packed {
    /// The digits, with four bits for each. The last digit is in the low bits. An
    /// operation with two numbers of 31 digits can make a number of 32 digits.
    digits: u128,
    /// True if the sign is minus.
    negative: bool,
}

impl Packed {
    /// Reads a number from storage. A digit or a sign that is not valid causes a data
    /// exception.
    ///
    /// - `all`: the digits and the sign. The sign is in the low four bits.
    #[inline]
    pub fn from_bits(all: u128) -> Result<Self, Trap> {
        let (digits, sign) = (all >> 4, all as u8 & 0x0F);
        if has_invalid_digit(digits) || sign <= 9 {
            return Err(ProgramCode::DATA.into());
        }
        Ok(Self { digits, negative: MINUS_SIGNS.contains(&sign) })
    }

    /// Writes the number. It loses digits on the left if they do not fit.
    ///
    /// - `bytes`: receives the number, 1 to 16 bytes.
    #[inline]
    pub fn write(self, bytes: &mut [u8]) {
        let sign = if self.negative { MINUS } else { PLUS };
        let all = (self.digits << 4 | u128::from(sign)).to_be_bytes();
        bytes.copy_from_slice(&all[MAXIMUM_LENGTH - bytes.len()..]);
    }

    /// Returns true if all digits are zero. The sign can be plus or minus.
    #[inline]
    pub fn is_zero(self) -> bool {
        self.digits == 0
    }

    /// Returns true if the sign is minus. Zero can have a minus sign.
    #[inline]
    pub fn is_negative(self) -> bool {
        self.negative
    }

    /// Returns the number of digits after the zeros on the left.
    #[inline]
    pub fn digit_count(self) -> u32 {
        (u128::BITS - self.digits.leading_zeros()).div_ceil(4)
    }

    /// Returns the same number, but changes a zero with a minus sign into a zero with a
    /// plus sign.
    #[inline]
    pub fn with_positive_zero(self) -> Self {
        Self { negative: self.negative && !self.is_zero(), ..self }
    }

    /// Moves the digits to the left. It loses the digits that go out of the number.
    ///
    /// - `count`: the number of digits, 0 to 31.
    #[inline]
    pub fn shift_left(self, count: u32) -> Self {
        Self { digits: self.digits << (4 * count), ..self }
    }

    /// Moves the digits to the right.
    ///
    /// - `count`: the number of digits, 1 to 32.
    /// - `rounding`: a digit. The function adds it to the last digit that goes out of the
    ///   number, and adds the carry to the result.
    #[inline]
    pub fn shift_right(self, count: u32, rounding: u8) -> Self {
        let digits = self.digits >> (4 * (count - 1));
        let carry = digits as u8 & 0x0F > 9 - rounding;
        Self { digits: add_digits(digits >> 4, carry.into()), ..self }
    }
}

/// The result of an operation that can have more digits than a packed decimal number.
#[derive(Clone, Copy, Debug)]
pub struct LongPacked {
    /// The digits, with four bits for each. The last digit is in the low bits.
    pub digits: Wide,
    /// True if the sign is minus. Zero can have a minus sign.
    pub negative: bool,
}

impl From<Packed> for LongPacked {
    /// Writes zeros on the left of a number.
    ///
    /// - `number`: the number.
    #[inline(always)]
    fn from(number: Packed) -> Self {
        Self { digits: number.digits.into(), negative: number.negative }
    }
}

impl LongPacked {
    /// Makes a number from a binary magnitude and a sign.
    ///
    /// - `magnitude`: the magnitude, with 64 decimal digits or less.
    /// - `negative`: true if the sign is minus.
    pub fn new(magnitude: Wide, negative: bool) -> Self {
        let digits = if magnitude.high == 0 {
            digits_of_integer(magnitude.low)
        } else {
            let (high, low) = wide::divide(magnitude, THIRTY_TWO_DIGITS);
            Wide { high: from_binary(high), low: from_binary(low) }
        };
        Self { digits, negative }
    }

    /// Multiplies two numbers. The product has all digits.
    ///
    /// - `first`, `second`: the numbers.
    pub fn product(first: Packed, second: Packed) -> Self {
        let product = wide::multiply(to_binary(first.digits), to_binary(second.digits));
        Self::new(product, first.negative != second.negative)
    }

    /// Writes zeros on the right of a number, and then divides it. The quotient has all
    /// digits before the point.
    ///
    /// - `dividend`: the number.
    /// - `count`: the number of zeros, 0 to 31.
    /// - `divisor`: the divisor. It must not be zero.
    pub fn shifted_quotient(dividend: Packed, count: u32, divisor: Packed) -> Self {
        let dividend = (to_binary(dividend.digits), dividend.negative);
        let moved = wide::multiply(dividend.0, 10_u128.pow(count));
        let (quotient, _) = wide::divide_long(moved, to_binary(divisor.digits));
        Self::new(quotient, dividend.1 != divisor.negative)
    }

    /// Moves the digits to the left.
    ///
    /// - `count`: the number of digits.
    #[inline]
    pub fn shift_left(self, count: u32) -> Self {
        Self { digits: self.digits << (4 * count), ..self }
    }

    /// Moves the digits to the right. It loses the digits that go out of the number.
    ///
    /// - `count`: the number of digits.
    #[inline]
    pub fn shift_right(self, count: u32) -> Self {
        Self { digits: self.digits >> (4 * count), ..self }
    }
}

impl Ord for Packed {
    /// Compares the values of two numbers.
    ///
    /// - `other`: the second number.
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let (first, second) = (self.with_positive_zero(), other.with_positive_zero());
        match (first.negative, second.negative) {
            (false, false) => first.digits.cmp(&second.digits),
            (true, true) => second.digits.cmp(&first.digits),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Packed {
    /// Compares the values of two numbers.
    ///
    /// - `other`: the second number.
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Packed {
    /// Returns true if two numbers have the same value.
    ///
    /// - `other`: the second number.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Packed {}

impl Neg for Packed {
    type Output = Self;

    /// Changes the sign, also if the number is zero.
    #[inline]
    fn neg(self) -> Self {
        Self { negative: !self.negative, ..self }
    }
}

impl Add for Packed {
    type Output = Self;

    /// Adds two numbers. The sum can have 32 digits.
    ///
    /// - `other`: the second number.
    #[inline]
    fn add(self, other: Self) -> Self {
        if self.negative == other.negative {
            return Self { digits: add_digits(self.digits, other.digits), ..self };
        }
        // Subtract the smaller number from the larger number.
        let (larger, smaller) =
            if self.digits >= other.digits { (self, other) } else { (other, self) };
        Self { digits: subtract_digits(larger.digits, smaller.digits), ..larger }
    }
}

impl Sub for Packed {
    type Output = Self;

    /// Subtracts a number. The difference can have 32 digits.
    ///
    /// - `other`: the number to subtract.
    #[inline]
    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

/// Makes an operator that changes the digits of two numbers into binary integers.
macro_rules! binary_operator {
    ($($(#[$doc:meta])* $operator:ident::$function:ident, $symbol:tt, $negative:expr;)*) => {$(
        impl $operator for Packed {
            type Output = Self;

            $(#[$doc])*
            fn $function(self, other: Self) -> Self {
                let digits = from_binary(to_binary(self.digits) $symbol to_binary(other.digits));
                Self { digits, negative: $negative(self, other) }
            }
        }
    )*};
}

binary_operator! {
    /// Multiplies two numbers. The product must have 32 digits or less. The signs of the
    /// two numbers select its sign, also if it is zero.
    ///
    /// - `other`: the second number.
    Mul::mul, *, |first: Self, second: Self| first.negative != second.negative;
    /// Divides by a number that is not zero. The signs of the two numbers select the sign
    /// of the quotient, also if it is zero.
    ///
    /// - `other`: the divisor.
    Div::div, /, |first: Self, second: Self| first.negative != second.negative;
    /// Returns the remainder of a division by a number that is not zero. The remainder
    /// has the sign of the dividend, also if it is zero.
    ///
    /// - `other`: the divisor.
    Rem::rem, %, |first: Self, _| first.negative;
}

impl From<i64> for Packed {
    /// Changes an integer into a packed decimal number.
    ///
    /// - `value`: the integer.
    fn from(value: i64) -> Self {
        Self { digits: from_binary(value.unsigned_abs().into()), negative: value < 0 }
    }
}

impl From<Packed> for i128 {
    /// Changes a packed decimal number into an integer.
    ///
    /// - `packed`: the number.
    fn from(packed: Packed) -> Self {
        let magnitude = to_binary(packed.digits) as Self;
        if packed.negative { -magnitude } else { magnitude }
    }
}

/// Returns true if one of the digits is more than 9.
///
/// - `digits`: the digits, with four bits for each.
#[inline(always)]
pub const fn has_invalid_digit(digits: u128) -> bool {
    // The high bit of the digit is one, and one of the next two bits is one.
    digits >> 3 & (digits >> 2 | digits >> 1) & ONES != 0
}

/// Changes 64 decimal digits into a binary integer. A digit that is not valid causes a data
/// exception. A number that has too many digits also causes a data exception.
///
/// - `digits`: the digits, with four bits for each.
/// - `maximum`: the maximum number of digits without the zeros on the left, 1 to 38.
pub fn integer_of_digits(digits: Wide, maximum: u32) -> Result<u128, Trap> {
    let has_overflow = match maximum.checked_sub(32) {
        Some(count) => digits.high >> (4 * count) != 0,
        None => digits.high != 0 || digits.low >> (4 * maximum) != 0,
    };
    if has_overflow || has_invalid_digit(digits.high) || has_invalid_digit(digits.low) {
        return Err(ProgramCode::DATA.into());
    }
    Ok(to_binary(digits.high) * THIRTY_TWO_DIGITS + to_binary(digits.low))
}

/// Changes a binary integer into 64 decimal digits.
///
/// - `value`: the integer.
pub fn digits_of_integer(value: u128) -> Wide {
    // Almost all numbers are small, and a division is slow.
    if value < THIRTY_TWO_DIGITS {
        return Wide { high: 0, low: from_binary(value) };
    }
    Wide {
        high: from_binary(value / THIRTY_TWO_DIGITS),
        low: from_binary(value % THIRTY_TWO_DIGITS),
    }
}

/// Removes the zones from 16 zoned digits.
///
/// - `zoned`: the digits, with eight bits for each.
pub const fn without_zones(zoned: u128) -> u64 {
    // Each step joins two adjacent groups of digits.
    let digits = zoned & (BYTES * 0x0F);
    let pairs = (digits | digits >> 4) & (u128::MAX / 0x101);
    let fours = (pairs | pairs >> 8) & (u128::MAX / 0x1_0001);
    let eights = (fours | fours >> 16) & (u128::MAX / 0x1_0000_0001);
    (eights | eights >> 32) as u64
}

/// Changes 16 digits into zoned digits. The zones are zero.
///
/// - `digits`: the digits, with four bits for each.
pub const fn with_empty_zones(digits: u64) -> u128 {
    // This is the opposite of `without_zones`.
    let all = digits as u128;
    let eights = (all | all << 32) & (u128::MAX / 0x1_0000_0001);
    let fours = (eights | eights << 16) & (u128::MAX / 0x1_0001);
    let pairs = (fours | fours << 8) & (u128::MAX / 0x101);
    (pairs | pairs << 4) & (BYTES * 0x0F)
}

/// Adds the digits of two numbers.
///
/// - `first`, `second`: the numbers, with 31 digits or less.
#[inline]
fn add_digits(first: u128, second: u128) -> u128 {
    // The sixes cause a carry of the binary addition if the sum of two digits is more
    // than 9. Then subtract six from each digit without a carry.
    let excess = first + SIXES;
    let sum = excess + second;
    let not_carried = !(excess ^ second ^ sum) & CARRIES;
    sum - (not_carried >> 2 | not_carried >> 3)
}

/// Subtracts the digits of two numbers.
///
/// - `larger`: the first number, with 31 digits or less.
/// - `smaller`: the number to subtract. It must not be more than the first number.
#[inline]
fn subtract_digits(larger: u128, smaller: u128) -> u128 {
    // A digit that borrows receives 16 and not 10. Thus subtract six from it.
    let difference = larger - smaller;
    let borrowed = (larger ^ smaller ^ difference) & CARRIES;
    difference - (borrowed >> 2 | borrowed >> 3)
}

/// Changes decimal digits into a binary integer.
///
/// - `digits`: the number, with 32 digits or less.
#[inline]
fn to_binary(digits: u128) -> u128 {
    /// Does the function for 16 digits. Each step joins two adjacent groups of digits.
    /// A group on the left has 10, 100, 10000 or 100000000 as its unit, and not 16,
    /// 256, 65536 or 4294967296. The step subtracts the difference.
    fn half(digits: u64) -> u64 {
        let pairs = digits - 0x6 * (digits >> 4 & 0x0F0F_0F0F_0F0F_0F0F);
        let fours = pairs - (0x100 - 100) * (pairs >> 8 & 0x00FF_00FF_00FF_00FF);
        let eights = fours - (0x1_0000 - 10_000) * (fours >> 16 & 0x0000_FFFF_0000_FFFF);
        eights - (0x1_0000_0000 - 100_000_000) * (eights >> 32)
    }
    u128::from(half((digits >> 64) as u64)) * SIXTEEN_DIGITS + u128::from(half(digits as u64))
}

/// Changes a binary integer into decimal digits.
///
/// - `value`: the integer, with 32 digits or less.
#[inline]
fn from_binary(value: u128) -> u128 {
    /// Does the function for 16 digits. Each step divides all groups of digits into
    /// two groups, and is the opposite of a step of [`to_binary`]. A multiplication and a
    /// shift replace each division.
    fn half(value: u64) -> u64 {
        let eights = value + (0x1_0000_0000 - 100_000_000) * (value / 100_000_000);
        let fours = in_halves(eights, 0x0000_0000_FFFF_FFFF, |lane| {
            lane + (0x1_0000 - 10_000) * (lane / 10_000)
        });
        let pairs = in_halves(fours, 0x0000_FFFF_0000_FFFF, |lanes| {
            lanes + (0x100 - 100) * ((lanes * 5243) >> 19 & 0x0000_007F_0000_007F)
        });
        in_halves(pairs, 0x00FF_00FF_00FF_00FF, |lanes| {
            lanes + 0x6 * ((lanes * 103) >> 10 & 0x000F_000F_000F_000F)
        })
    }

    /// Applies a function to the even groups and to the odd groups of a number. Thus each
    /// group has zeros on its left, and its product has sufficient space.
    ///
    /// - `value`: the number.
    /// - `even`: the bits of the even groups.
    /// - `change`: the function.
    fn in_halves(value: u64, even: u64, change: impl Fn(u64) -> u64) -> u64 {
        let width = even.trailing_ones();
        change(value & even) | change(value >> width & even) << width
    }

    if value < SIXTEEN_DIGITS {
        return half(value as u64).into();
    }
    let (high, low) = (value / SIXTEEN_DIGITS, value % SIXTEEN_DIGITS);
    u128::from(half(high as u64)) << 64 | u128::from(half(low as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a packed decimal number from an integer with 31 digits or less.
    fn packed(value: i128) -> Packed {
        Packed { digits: from_binary(value.unsigned_abs()), negative: value < 0 }
    }

    /// Integers with different numbers of digits.
    fn values() -> Vec<i128> {
        let random = |state: &i128| Some(state.wrapping_mul(0x5851_F42D_4C95_7F2D) + 0x1405_7B7F);
        let largest = 10i128.pow(MAXIMUM_DIGITS) - 1;
        std::iter::successors(Some(1), random)
            .take(200)
            .zip((0..MAXIMUM_DIGITS).cycle())
            .map(|(value, digits)| value % 10i128.pow(digits + 1))
            .chain([0, 1, -1, 9, 10, largest, -largest, i64::MAX.into(), i64::MIN.into()])
            .collect()
    }

    #[test]
    fn numbers_keep_their_value() {
        for value in values() {
            let mut bytes = [0xFF; MAXIMUM_LENGTH];
            packed(value).write(&mut bytes);
            // The hexadecimal digits of the bytes are the decimal digits.
            let sign = if value < 0 { 'd' } else { 'c' };
            let text = format!("{:031}{sign}", value.unsigned_abs());
            assert_eq!(format!("{:032x}", u128::from_be_bytes(bytes)), text);
            let read = Packed::from_bits(u128::from_be_bytes(bytes)).unwrap();
            assert_eq!(i128::from(read), value);
            assert_eq!(
                read.digit_count(),
                value.unsigned_abs().checked_ilog10().map_or(0, |n| n + 1)
            );
        }
        let mut bytes = [0; 3];
        Packed::from(-1234).write(&mut bytes);
        assert_eq!(bytes, [0x01, 0x23, 0x4D]);
    }

    #[test]
    fn arithmetic_agrees_with_integers() {
        let values = values();
        for (&a, &b) in values.iter().zip(values.iter().rev().chain(&values[..40])) {
            let (first, second) = (packed(a), packed(b));
            assert_eq!(i128::from(first + second), a + b);
            assert_eq!(i128::from(first - second), a - b);
            assert_eq!(first.cmp(&second), a.cmp(&b));
            if let Some(product) = a.checked_mul(b).filter(|p| p.unsigned_abs() < 10u128.pow(31)) {
                assert_eq!(i128::from(first * second), product);
            }
            if b != 0 {
                assert_eq!(i128::from(first / second), a / b);
                assert_eq!(i128::from(first % second), a % b);
            }
            let product = LongPacked::product(first, second);
            assert_eq!(product.negative, (a < 0) != (b < 0));
            if let Some(expected) = a.checked_mul(b) {
                assert_eq!(product.digits, digits_of_integer(expected.unsigned_abs()));
            }
            if b != 0 {
                // The quotient of a number with 62 digits.
                let count = 31;
                let quotient = LongPacked::shifted_quotient(first, count, second);
                let (left, right) = (a.unsigned_abs(), 10u128.pow(count));
                let (expected, _) =
                    wide::divide_long(wide::multiply(left, right), b.unsigned_abs());
                let high = integer_of_digits(quotient.digits >> 128, 32).unwrap();
                let low = integer_of_digits(quotient.digits.low.into(), 32).unwrap();
                assert_eq!(wide::divide(expected, THIRTY_TWO_DIGITS), (high, low));
            }
            for count in 1..32 {
                let unit = 10i128.pow(count - 1);
                let rounded = (a.abs() / unit + 5) / 10 * a.signum();
                assert_eq!(i128::from(first.shift_right(count, 5)), rounded);
            }
        }
        assert!(packed(10i128.pow(31) - 1).shift_right(32, 9).is_zero());
        assert_eq!(-packed(0), packed(0));
    }

    #[test]
    fn signs_and_invalid_data() {
        let read = |bits| Packed::from_bits(bits).map(i128::from);
        for (sign, value) in [(0xA, 5), (0xB, -5), (0xC, 5), (0xD, -5), (0xE, 5), (0xF, 5)] {
            assert_eq!(read(0x50 | sign), Ok(value));
        }
        // Put an incorrect digit in each place.
        for place in 1..32 {
            assert!(read(9 << (4 * place) | 0xC).is_ok());
            assert!(read(10 << (4 * place) | 0xC).is_err());
        }
        for bits in [0x0059, 0x99FC] {
            assert_eq!(read(bits), Err(ProgramCode::DATA.into()));
        }
    }
}
