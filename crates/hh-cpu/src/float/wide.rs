// SPDX-License-Identifier: QPL-1.0

//! Arithmetic with integers of 256 bits, for extended floating-point numbers.

use std::ops::{Shl, Shr};

/// An integer of 256 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wide {
    /// The high 128 bits.
    pub high: u128,
    /// The low 128 bits.
    pub low: u128,
}

impl From<u128> for Wide {
    /// Writes zeros on the left of an integer.
    ///
    /// - `low`: the integer.
    #[inline(always)]
    fn from(low: u128) -> Self {
        Self { high: 0, low }
    }
}

impl Shl<u32> for Wide {
    type Output = Self;

    /// Moves the bits to the left. It loses the bits that go out of the integer.
    ///
    /// - `count`: the number of bits.
    #[inline]
    fn shl(self, count: u32) -> Self {
        match count {
            0 => self,
            1..128 => Self {
                high: self.high << count | self.low >> (128 - count),
                low: self.low << count,
            },
            _ => Self { high: self.low.checked_shl(count - 128).unwrap_or(0), low: 0 },
        }
    }
}

impl Shr<u32> for Wide {
    type Output = Self;

    /// Moves the bits to the right. It loses the bits that go out of the integer.
    ///
    /// - `count`: the number of bits.
    #[inline]
    fn shr(self, count: u32) -> Self {
        match count {
            0 => self,
            1..128 => Self {
                high: self.high >> count,
                low: self.low >> count | self.high << (128 - count),
            },
            _ => Self::from(self.high.checked_shr(count - 128).unwrap_or(0)),
        }
    }
}

/// Multiplies two integers. The product has all bits.
///
/// - `first`, `second`: the integers.
pub const fn multiply(first: u128, second: u128) -> Wide {
    const LOW: u128 = u64::MAX as u128;
    let (a, b, c, d) = (first >> 64, first & LOW, second >> 64, second & LOW);
    // The two middle products start at bit 64.
    let (right, middle_1, middle_2, left) = (b * d, a * d, b * c, a * c);
    let middle = (right >> 64) + (middle_1 & LOW) + (middle_2 & LOW);
    Wide {
        high: left + (middle_1 >> 64) + (middle_2 >> 64) + (middle >> 64),
        low: middle << 64 | right & LOW,
    }
}

/// Divides an integer of 192 bits by an integer of 128 bits. Returns the quotient and the
/// remainder.
///
/// - `high`: the high 128 bits of the dividend. It must be less than the divisor.
/// - `low`: the low 64 bits of the dividend.
/// - `divisor`: the divisor. Its high bit must be one.
const fn divide_step(high: u128, low: u64, divisor: u128) -> (u64, u128) {
    let (left, right) = (divisor >> 64, divisor & u64::MAX as u128);
    // Use only the left half of the divisor. The result can be too large by two or less.
    let (mut quotient, mut rest) = if high >> 64 >= left {
        (1 << 64, high - (left << 64))
    } else {
        (high / left, high % left)
    };
    while rest >> 64 == 0 && (quotient >> 64 != 0 || quotient * right > rest << 64 | low as u128) {
        quotient -= 1;
        rest += left;
    }
    // The low 128 bits are sufficient, because the remainder is less than the divisor.
    let dividend = high << 64 | low as u128;
    (quotient as u64, dividend.wrapping_sub(quotient.wrapping_mul(divisor)))
}

/// Divides an integer of 256 bits by an integer of 128 bits. Returns the quotient and the
/// remainder.
///
/// - `dividend`: the dividend. Its high half must be less than the divisor.
/// - `divisor`: the divisor.
pub const fn divide(dividend: Wide, divisor: u128) -> (u128, u128) {
    debug_assert!(dividend.high < divisor);
    // Move the high bit of the divisor to the left.
    let shift = divisor.leading_zeros();
    let divisor = divisor << shift;
    let moved = if shift == 0 { 0 } else { dividend.low >> (128 - shift) };
    let (high, low) = (dividend.high << shift | moved, dividend.low << shift);
    let (first, rest) = divide_step(high, (low >> 64) as u64, divisor);
    let (second, rest) = divide_step(rest, low as u64, divisor);
    ((first as u128) << 64 | second as u128, rest >> shift)
}

/// Divides an integer of 256 bits by an integer of 128 bits. Returns the quotient and the
/// remainder. The quotient can also have 256 bits.
///
/// - `dividend`: the dividend.
/// - `divisor`: the divisor. It must not be zero.
pub const fn divide_long(dividend: Wide, divisor: u128) -> (Wide, u128) {
    if dividend.high == 0 {
        return (Wide { high: 0, low: dividend.low / divisor }, dividend.low % divisor);
    }
    let rest = Wide { high: dividend.high % divisor, low: dividend.low };
    let (low, remainder) = divide(rest, divisor);
    (Wide { high: dividend.high / divisor, low }, remainder)
}

/// Calculates a square root, and ignores the digits after the point.
///
/// - `value`: the integer. Its high half must not be zero.
pub fn square_root(value: Wide) -> u128 {
    // Newton's method. The root of the high half gives 64 bits of the result. It is not less
    // than the result, and thus each step makes it smaller until it is correct.
    let mut root = value
        .high
        .isqrt()
        .checked_add(1)
        .and_then(|root| root.checked_mul(1 << 64))
        .unwrap_or(u128::MAX);
    loop {
        if value.high >= root {
            return root;
        }
        let quotient = divide(value, root).0;
        if quotient >= root {
            return root;
        }
        root = quotient + (root - quotient) / 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers with many different bits.
    fn numbers() -> impl Iterator<Item = u128> {
        let next = |number: &u128| {
            Some(
                number.wrapping_mul(0x2360_ED05_1FC6_5DA4_4385_DF64_9FCC_F645).wrapping_add(0x1357),
            )
        };
        std::iter::successors(Some(0x1234_5678), next)
            .take(300)
            .zip((0..100).cycle())
            .map(|(number, shift)| (number >> shift) | 1)
            .chain([1, u128::MAX, u128::MAX << 64, 1 << 127, (1 << 64) - 1, u128::MAX - 1])
    }

    /// Adds a number to a product.
    fn add(wide: Wide, number: u128) -> Wide {
        let (low, carry) = wide.low.overflowing_add(number);
        Wide { high: wide.high + u128::from(carry), low }
    }

    #[test]
    fn division_is_the_opposite_of_multiplication() {
        assert_eq!(multiply(u128::MAX, u128::MAX), Wide { high: u128::MAX - 1, low: 1 });
        for (a, b) in numbers().zip(numbers().skip(7)) {
            for rest in [0, b / 2, b - 1] {
                let product = add(multiply(a, b), rest);
                assert_eq!(divide(product, b), (a, rest), "{a:X} {b:X}");
                assert_eq!(divide_long(product, b), (a.into(), rest), "{a:X} {b:X}");
            }
        }
    }

    #[test]
    fn a_long_quotient_keeps_all_bits() {
        let dividend = Wide { high: 7, low: 9 };
        assert_eq!(divide_long(dividend, 1), (dividend, 0));
        assert_eq!(divide_long(dividend, 2), (Wide { high: 3, low: 1 << 127 | 4 }, 1));
    }

    #[test]
    fn shifts_use_both_halves() {
        for number in numbers() {
            for count in [0, 1, 64, 127] {
                let expected = multiply(number, 1 << count);
                assert_eq!(Wide::from(number) << count, expected);
                assert_eq!(expected >> count, number.into());
            }
            assert_eq!(Wide::from(number) << 130, Wide { high: number << 2, low: 0 });
            assert_eq!(Wide { high: number, low: 5 } >> 130, (number >> 2).into());
            assert_eq!(Wide::from(number) << 256, 0.into());
            assert_eq!(Wide { high: number, low: 0 } >> 256, 0.into());
        }
    }

    #[test]
    fn square_root_is_correct() {
        for root in numbers().filter(|number| number >> 65 != 0) {
            let square = multiply(root, root);
            assert_eq!(square_root(square), root);
            // The square of the next number is larger by two times the root plus one.
            assert_eq!(square_root(add(square, root)), root);
            let before = if square.low == 0 {
                Wide { high: square.high - 1, low: u128::MAX }
            } else {
                Wide { low: square.low - 1, ..square }
            };
            assert_eq!(square_root(before), root - 1);
        }
    }
}
