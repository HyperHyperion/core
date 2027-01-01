// SPDX-License-Identifier: QPL-1.0

//! Exact conversions between binary and decimal numbers of any size.
//!
//! Each conversion makes a result with more digits than the largest format. If the result is
//! not exact, its last digit shows that. Thus the function that makes the result short
//! rounds correctly. A hexadecimal number is always equal to a binary number.
//!
//! An extended number can contain a power of ten with more than 4900 digits. The type
//! `Long` contains integers of this size. It is not necessary for small exponents, and then
//! the conversion uses only integers of 256 bits.
//!
//! Hyperion rounds a product of approximate powers. Thus this module is not a translation.

use std::cmp::Ordering;

use super::wide::{self, Wide};
use super::{binary, decimal};

/// The largest power of five that has 128 bits or less.
const LARGEST_SHORT_POWER: u32 = 55;
/// The largest power of five that has 64 bits or less.
const LARGEST_WORD_POWER: u32 = 27;
/// The number of bits in a result that is a binary integer. One more bit shows that it is not
/// exact.
const BINARY_BITS: i32 = 126;
/// The smallest exponent of the first digit in a result that is a decimal integer. One more
/// digit shows that it is not exact.
const DECIMAL_EXPONENT: i32 = 35;
/// The bit of a fraction that shows a quiet NaN.
const QUIET_BIT: u128 = 1 << 127;

/// An integer with many bits.
struct Long {
    /// The digits. Each digit has 64 bits, and the first digit has the smallest weight.
    words: [u64; Self::CAPACITY],
    /// The number of digits in use. The other digits are zero.
    length: usize,
}

impl Long {
    /// The number of digits. The largest integer is 5 to the power 6210, multiplied by a
    /// number of 128 bits.
    const CAPACITY: usize = 256;

    /// Calculates a power of five.
    ///
    /// - `exponent`: the exponent.
    fn power_of_five(exponent: u32) -> Self {
        let mut power = Self { words: [0; Self::CAPACITY], length: 1 };
        power.words[0] = 5_u64.pow(exponent % LARGEST_WORD_POWER);
        for _ in 0..exponent / LARGEST_WORD_POWER {
            power.multiply(const { 5_u64.pow(LARGEST_WORD_POWER) });
        }
        power
    }

    /// Multiplies by an integer of 64 bits.
    ///
    /// - `factor`: the integer.
    fn multiply(&mut self, factor: u64) {
        let mut carry = 0;
        for word in &mut self.words[..self.length] {
            (*word, carry) = word.carrying_mul(factor, carry);
        }
        if carry != 0 {
            self.words[self.length] = carry;
            self.length += 1;
        }
    }

    /// Multiplies by an integer of 128 bits.
    ///
    /// - `factor`: the integer.
    fn times(&self, factor: u128) -> Self {
        let mut product = Self { words: [0; Self::CAPACITY], length: self.length + 2 };
        for (start, factor) in [factor as u64, (factor >> 64) as u64].into_iter().enumerate() {
            let mut carry = 0;
            for (word, sum) in self.words[..=self.length].iter().zip(&mut product.words[start..]) {
                (*sum, carry) = word.carrying_mul_add(factor, *sum, carry);
            }
        }
        product
    }

    /// Returns the number of bits without the zeros on the left.
    fn bit_count(&self) -> u32 {
        let last = self.words[..self.length].iter().rposition(|&word| word != 0);
        last.map_or(0, |index| 64 * (index as u32 + 1) - self.words[index].leading_zeros())
    }

    /// Returns 128 bits of the integer.
    ///
    /// - `first`: the number of bits on the right that are not in the result.
    fn bits_from(&self, first: u32) -> u128 {
        let word = |index: u32| {
            u128::from(self.words.get((first / 64 + index) as usize).copied().unwrap_or(0))
        };
        let right = Wide { high: word(2), low: word(1) << 64 | word(0) };
        (right >> (first % 64)).low
    }

    /// Compares with an integer that has only zeros on the right.
    ///
    /// - `bits`: the other bits of the integer.
    /// - `zeros`: the number of zeros.
    fn compare_shifted(&self, bits: u128, zeros: u32) -> Ordering {
        let rest = || {
            let (words, bits) = ((zeros / 64) as usize, zeros % 64);
            let has_rest = self.words[..words].iter().any(|&word| word != 0)
                || self.words[words] & ((1 << bits) - 1) != 0;
            if has_rest { Ordering::Greater } else { Ordering::Equal }
        };
        let is_longer = self.bit_count() > zeros + 128;
        if is_longer { Ordering::Greater } else { self.bits_from(zeros).cmp(&bits).then_with(rest) }
    }
}

/// Calculates `number * 5^five * 2^two`. Returns the integer part of the result, and true if
/// the result is an integer. The integer part must have 127 bits or less.
///
/// - `number`: an odd or even integer of 126 bits or less. It must not be zero.
/// - `five`, `two`: the exponents. If `five` is less than zero, `two` must be large enough to
///   give the result 64 bits or more.
fn scale(number: u128, five: i32, two: i32) -> (u128, bool) {
    let power = five.unsigned_abs();
    let is_short = power <= LARGEST_SHORT_POWER;
    if five >= 0 {
        // A product with a power of five has the same number of zeros on the right.
        let is_exact = two >= -(number.trailing_zeros() as i32);
        let product = if is_short {
            let product = wide::multiply(number, 5_u128.pow(power));
            if two >= 0 { product << two as u32 } else { product >> two.unsigned_abs() }.low
        } else {
            // The result of a product with this size is always shorter than the product.
            Long::power_of_five(power).times(number).bits_from(two.unsigned_abs())
        };
        return (product, is_exact);
    }

    let two = two as u32;
    if is_short {
        let (quotient, rest) = wide::divide(Wide::from(number) << two, 5_u128.pow(power));
        return (quotient, rest == 0);
    }
    // Divide with the first 128 bits of the divisor. The quotient can be too large by a small
    // number, because the other bits of the divisor are not zero.
    let divisor = Long::power_of_five(power);
    let lost = divisor.bit_count() - 128;
    let (mut quotient, _) =
        wide::divide(Wide::from(number) << (two - lost), divisor.bits_from(lost));
    loop {
        match divisor.times(quotient).compare_shifted(number, two) {
            Ordering::Less => return (quotient, false),
            Ordering::Equal => return (quotient, true),
            Ordering::Greater => quotient -= 1,
        }
    }
}

/// Returns the integer part of a product with the logarithm of a base.
///
/// - `exponent`: the exponent of the base.
/// - `logarithm`: the logarithm of the base, multiplied by 2 to the power 32.
const fn multiply_logarithm(exponent: i32, logarithm: i64) -> i32 {
    ((exponent as i64 * logarithm) >> 32) as i32
}

impl From<decimal::Number> for binary::Number {
    /// Converts a decimal number. If the value has too many bits, the last bit of the
    /// significand is one.
    ///
    /// The payload of a NaN keeps its value. The first bit of a binary payload has the
    /// smallest weight.
    ///
    /// - `source`: the decimal number.
    fn from(source: decimal::Number) -> Self {
        /// The binary logarithm of five.
        const LOGARITHM: i64 = 9_972_605_231;
        let decimal::Number { kind, negative, exponent, coefficient } = source;
        let payload = coefficient.reverse_bits() >> 1;
        let (kind, significand) = match kind {
            decimal::Kind::Finite if coefficient == 0 => (binary::Kind::Zero, 0),
            decimal::Kind::Finite => {
                let bits = 128 - coefficient.leading_zeros() as i32;
                let shift = BINARY_BITS - bits - multiply_logarithm(exponent, LOGARITHM);
                let (integer, is_exact) = scale(coefficient, exponent, shift);
                let number = Self::integer(negative, integer << 1 | u128::from(!is_exact));
                return Self { exponent: number.exponent - 1 - shift + exponent, ..number };
            }
            decimal::Kind::Infinity | decimal::Kind::ZeroDivide => (binary::Kind::Infinity, 0),
            decimal::Kind::QuietNan => (binary::Kind::Nan, QUIET_BIT | payload),
            decimal::Kind::SignalingNan => (binary::Kind::Nan, payload),
        };
        Self { significand, ..Self::of_kind(kind, negative) }
    }
}

impl From<binary::Number> for decimal::Number {
    /// Converts a binary number of 113 bits or less. If the value has too many digits, the
    /// last digit of the coefficient is one.
    ///
    /// The payload of a NaN keeps its value. The first bit of a binary payload has the
    /// smallest weight.
    ///
    /// - `source`: the binary number.
    fn from(source: binary::Number) -> Self {
        /// The decimal logarithm of two.
        const LOGARITHM: i64 = 1_292_913_986;
        let binary::Number { kind, negative, exponent, significand } = source;
        let kind = match kind {
            binary::Kind::Zero => return Self::finite(negative, 0, 0),
            binary::Kind::Finite => {
                // Make the smallest integer, and its exponent.
                let zeros = significand.trailing_zeros();
                let unit = exponent - 127 + zeros as i32;
                let shift = DECIMAL_EXPONENT - multiply_logarithm(exponent, LOGARITHM);
                let (integer, is_exact) = scale(significand >> zeros, shift, unit + shift);
                return if is_exact {
                    Self::finite(negative, integer, -shift)
                } else {
                    Self::finite(negative, integer * 10 + 1, -shift - 1)
                };
            }
            binary::Kind::Infinity | binary::Kind::ZeroDivide => decimal::Kind::Infinity,
            binary::Kind::Nan if source.is_signaling() => decimal::Kind::SignalingNan,
            binary::Kind::Nan => decimal::Kind::QuietNan,
        };
        let coefficient = (significand << 1).reverse_bits();
        Self { coefficient, ..Self::of_kind(kind, negative) }
    }
}
