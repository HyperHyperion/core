// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Arithmetic with hexadecimal floating-point numbers.
//!
//! The value of a number is its fraction, multiplied by a power of 16. The point is at the
//! left of the fraction. The characteristic is the exponent plus 64. A number is normalized
//! if the first digit of its fraction is not zero.
//!
//! The functions here do not examine the characteristic of a result. [`complete`] does this
//! for all instructions, and it also makes the program exceptions.

use std::ops::{Add, AddAssign, Neg, Shl, Shr, Sub};

use super::wide::{self, Wide};
use super::{FloatSize, Loss, Rounding, binary};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;

/// The characteristic of a number with the exponent zero.
pub const EXCESS: i32 = 64;

/// The size of a hexadecimal number. The integer type holds the bits of the number, or only
/// its fraction. There are two or more free digits at the left of a fraction.
pub trait HexFloat:
    FloatSize
    + Ord
    + Default
    + From<u8>
    + Into<u128>
    + Add<Output = Self>
    + AddAssign
    + Sub<Output = Self>
    + Shl<u32, Output = Self>
    + Shr<u32, Output = Self>
{
    /// The number of hexadecimal digits in the fraction.
    const DIGITS: u32;

    /// Divides the bits of a number into its three parts.
    fn unpack(self) -> Number<Self>;

    /// Puts the three parts of a number together. It uses only the low seven bits of the
    /// characteristic.
    ///
    /// - `number`: the number.
    fn pack(number: Number<Self>) -> Self;

    /// Puts the three parts of a number together. If the fraction of an extended number is
    /// zero, only the sign stays.
    ///
    /// - `number`: the number.
    #[inline(always)]
    fn pack_clean(number: Number<Self>) -> Self {
        Self::pack(number)
    }

    /// Returns the number of zeros at the left of the first bit that is one.
    fn zeros(self) -> u32;

    /// Multiplies two fractions. The product has one digit more than a fraction. The digits
    /// that do not fit are lost.
    ///
    /// - `other`: the other fraction.
    fn product(self, other: Self) -> Self;

    /// Divides two fractions. The digits after the quotient are lost.
    ///
    /// - `divisor`: the other fraction. It must not be zero.
    /// - `digits`: the number of zeros that the function adds at the right of the dividend.
    fn quotient(self, divisor: Self, digits: u32) -> Self;

    /// Calculates the square root of a fraction. The digits after the root are lost.
    ///
    /// - `digits`: the number of zeros that the function adds at the right of the fraction.
    fn root(self, digits: u32) -> Self;
}

/// Implements [`HexFloat`] for a number that is in one register.
///
/// - `$wide`: an integer type that can hold two fractions.
macro_rules! hex_float {
    ($($size:ty, $wide:ty, $digits:literal;)*) => {$(
        impl HexFloat for $size {
            const DIGITS: u32 = $digits;

            #[inline(always)]
            fn unpack(self) -> Number<Self> {
                Number {
                    negative: self >> ($digits * 4 + 7) != 0,
                    characteristic: (self >> ($digits * 4) & 0x7F) as i32,
                    fraction: self & ((1 << ($digits * 4)) - 1),
                }
            }

            #[inline(always)]
            fn pack(number: Number<Self>) -> Self {
                Self::from(number.negative) << ($digits * 4 + 7)
                    | (number.characteristic as Self & 0x7F) << ($digits * 4)
                    | number.fraction
            }

            #[inline(always)]
            fn zeros(self) -> u32 {
                self.leading_zeros()
            }

            #[inline(always)]
            fn product(self, other: Self) -> Self {
                (<$wide>::from(self) * <$wide>::from(other) >> (($digits - 1) * 4)) as Self
            }

            #[inline(always)]
            fn quotient(self, divisor: Self, digits: u32) -> Self {
                ((<$wide>::from(self) << (digits * 4)) / <$wide>::from(divisor)) as Self
            }

            #[inline(always)]
            fn root(self, digits: u32) -> Self {
                (<$wide>::from(self) << (digits * 4)).isqrt() as Self
            }
        }
    )*};
}

hex_float! {
    u32, u64, 6;
    u64, u128, 14;
}

impl HexFloat for u128 {
    const DIGITS: u32 = 2 * u64::DIGITS;

    #[inline(always)]
    fn unpack(self) -> Number<Self> {
        // The sign and the characteristic of the second register have no effect.
        let (high, low) = (((self >> 64) as u64).unpack(), (self as u64).unpack());
        Number {
            negative: high.negative,
            characteristic: high.characteristic,
            fraction: Self::from(high.fraction) << 56 | Self::from(low.fraction),
        }
    }

    #[inline(always)]
    fn pack(number: Number<Self>) -> Self {
        let Number { negative, characteristic, fraction } = number;
        let high = Number { negative, characteristic, fraction: (fraction >> 56) as u64 };
        let low = Number {
            negative,
            // The digits of the second register have less weight.
            characteristic: characteristic - u64::DIGITS as i32,
            fraction: fraction as u64 & ((1 << 56) - 1),
        };
        Self::from(u64::pack(high)) << 64 | Self::from(u64::pack(low))
    }

    #[inline(always)]
    fn pack_clean(number: Number<Self>) -> Self {
        if number.fraction == 0 {
            // Both registers have the sign.
            return Self::from(number.negative) * (1 << 127 | 1 << 63);
        }
        Self::pack(number)
    }

    #[inline(always)]
    fn zeros(self) -> u32 {
        self.leading_zeros()
    }

    #[inline(always)]
    fn product(self, other: Self) -> Self {
        // Move the digits such that the necessary part of the product is the high half.
        wide::multiply(self << 16, other << 4).high
    }

    #[inline(always)]
    fn quotient(self, divisor: Self, digits: u32) -> Self {
        wide::divide(shift(self, digits), divisor).0
    }

    #[inline(always)]
    fn root(self, digits: u32) -> Self {
        wide::square_root(shift(self, digits))
    }
}

/// Adds zeros at the right of a fraction.
///
/// - `fraction`: the fraction.
/// - `digits`: the number of zeros, 1 to 31.
fn shift(fraction: u128, digits: u32) -> Wide {
    Wide { high: fraction >> (128 - digits * 4), low: fraction << (digits * 4) }
}

/// The three parts of a hexadecimal number. The characteristic can be too small or too
/// large for the format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Number<F> {
    /// True if the sign is minus.
    pub negative: bool,
    /// The exponent plus 64.
    pub characteristic: i32,
    /// The digits after the point.
    pub fraction: F,
}

impl<F: HexFloat> Number<F> {
    /// Makes a number from a fraction that has one more digit at the right, the guard digit.
    /// The result is normalized.
    ///
    /// - `self`: a number whose fraction has the guard digit.
    #[inline(always)]
    fn normalize_guarded(mut self) -> Self {
        if self.fraction >> (F::DIGITS * 4) != F::default() {
            self.fraction = self.fraction >> 4;
            return self;
        }
        self.characteristic -= 1;
        self.normalize()
    }

    /// Removes the zeros at the left of the fraction. The result is zero if the fraction is
    /// zero.
    #[inline(always)]
    pub fn normalize(self) -> Self {
        if self.fraction == F::default() {
            return Self::default();
        }
        let free_digits = 2 * size_of::<F>() as u32 - F::DIGITS;
        let digits = self.fraction.zeros() / 4 - free_digits;
        Self {
            characteristic: self.characteristic - digits as i32,
            fraction: self.fraction << (digits * 4),
            ..self
        }
    }

    /// Changes a number to a size that is not smaller. It adds zeros at the right.
    ///
    /// - `L`: the size of the result.
    #[inline(always)]
    pub fn lengthen<L: HexFloat + From<F>>(self) -> Number<L> {
        Number {
            negative: self.negative,
            characteristic: self.characteristic,
            fraction: <L as From<F>>::from(self.fraction) << ((L::DIGITS - F::DIGITS) * 4),
        }
    }

    /// Adds two numbers after it moved the digits of the number with the smaller
    /// characteristic. The sum has the guard digit.
    ///
    /// - `other`: the other number.
    #[inline(always)]
    fn add_guarded(self, other: Self) -> Self {
        let (large, small) =
            if self.characteristic >= other.characteristic { (self, other) } else { (other, self) };
        let distance = (large.characteristic - small.characteristic) as u32;
        let first = large.fraction << 4;
        let second = match distance {
            0 => small.fraction << 4,
            _ if distance > F::DIGITS => F::default(),
            _ => small.fraction >> ((distance - 1) * 4),
        };
        let (negative, fraction) = if large.negative == small.negative {
            (large.negative, first + second)
        } else if first >= second {
            (large.negative, first - second)
        } else {
            (small.negative, second - first)
        };
        Self { negative, fraction, ..large }
    }

    /// Adds two numbers.
    ///
    /// If the fraction of the sum is zero, the characteristic shows the significance that
    /// was lost.
    ///
    /// - `NORMALIZE`: true to remove the zeros at the left of the sum.
    /// - `other`: the other number.
    #[inline(always)]
    pub fn plus<const NORMALIZE: bool>(self, other: Self) -> Self {
        let sum = self.add_guarded(other);
        let result = if sum.fraction >> ((F::DIGITS + 1) * 4) != F::default() {
            // The sum has a carry at the left.
            Self { characteristic: sum.characteristic + 1, fraction: sum.fraction >> 8, ..sum }
        } else if NORMALIZE && sum.fraction != F::default() {
            sum.normalize_guarded()
        } else {
            Self { fraction: sum.fraction >> 4, ..sum }
        };
        Self { negative: result.negative && result.fraction != F::default(), ..result }
    }

    /// Compares two numbers, and returns the condition code.
    ///
    /// - `other`: the other number.
    #[inline(always)]
    pub fn compare(self, other: Self) -> u8 {
        self.add_guarded(-other).condition()
    }

    /// Returns the condition code that shows the sign: 0 for zero, 1 for a negative number
    /// and 2 for a positive number.
    #[inline(always)]
    pub fn condition(self) -> u8 {
        match (self.fraction == F::default(), self.negative) {
            (true, _) => 0,
            (false, true) => 1,
            (false, false) => 2,
        }
    }

    /// Multiplies two numbers.
    ///
    /// - `other`: the other number.
    #[inline(always)]
    pub fn multiply(self, other: Self) -> Self {
        let (first, second) = (self.normalize(), other.normalize());
        Self {
            negative: first.negative != second.negative,
            characteristic: first.characteristic + second.characteristic - EXCESS,
            fraction: first.fraction.product(second.fraction),
        }
        .normalize_guarded()
    }

    /// Divides two numbers.
    ///
    /// - `divisor`: the other number.
    #[inline(always)]
    pub fn divide(self, divisor: Self) -> Result<Self, Trap> {
        let (first, second) = (self.normalize(), divisor.normalize());
        if second.fraction == F::default() {
            return Err(ProgramCode::FLOATING_POINT_DIVIDE.into());
        }
        if first.fraction == F::default() {
            return Ok(Self::default());
        }
        // Calculate only as many digits as the result has.
        let carry = first.fraction >= second.fraction;
        Ok(Self {
            negative: first.negative != second.negative,
            characteristic: first.characteristic - second.characteristic
                + EXCESS
                + i32::from(carry),
            fraction: first.fraction.quotient(second.fraction, F::DIGITS - u32::from(carry)),
        })
    }

    /// Divides a number by two.
    #[inline(always)]
    pub fn halve(self) -> Self {
        Self { fraction: self.fraction << 3, ..self }.normalize_guarded()
    }

    /// Calculates the square root.
    pub fn square_root(self) -> Result<Self, Trap> {
        let number = self.normalize();
        if number.fraction == F::default() {
            return Ok(number);
        }
        if number.negative {
            return Err(ProgramCode::SQUARE_ROOT.into());
        }
        // The exponent must be even. If it is odd, move the fraction one digit to the right.
        let is_odd = number.characteristic & 1;
        // The root has one more digit, which the function uses for the rounding.
        let root = number.fraction.root(F::DIGITS + 2 - is_odd as u32);
        Ok(Self {
            negative: false,
            characteristic: (number.characteristic + is_odd + EXCESS) / 2,
            fraction: (root + F::from(8)) >> 4,
        })
    }
}

impl<F> Neg for Number<F> {
    type Output = Self;

    #[inline(always)]
    fn neg(self) -> Self {
        Self { negative: !self.negative, ..self }
    }
}

/// A size that is not smaller than the size `S`.
pub trait Shorten<S: HexFloat>: HexFloat {
    /// Returns the low bits of a fraction.
    fn low(self) -> S;

    /// Changes a number to the smaller size. The digits that do not fit are lost.
    ///
    /// - `number`: the number.
    #[inline(always)]
    fn shorten(number: Number<Self>) -> Number<S> {
        Number {
            negative: number.negative,
            characteristic: number.characteristic,
            fraction: (number.fraction >> ((Self::DIGITS - S::DIGITS) * 4)).low(),
        }
    }

    /// Changes a number to the smaller size. It adds one to the last digit if the first
    /// digit that does not fit is 8 or more.
    ///
    /// - `number`: the number.
    #[inline(always)]
    fn round(number: Number<Self>) -> Number<S> {
        let half = Self::from(8) << ((Self::DIGITS - S::DIGITS - 1) * 4);
        let sum = number.fraction + half;
        if sum >> (Self::DIGITS * 4) != Self::default() {
            let characteristic = number.characteristic + 1;
            return Self::shorten(Number { characteristic, fraction: sum >> 4, ..number });
        }
        Self::shorten(Number { fraction: sum, ..number })
    }
}

/// Implements [`Shorten`].
macro_rules! shorten {
    ($($large:ty => $small:ty),*) => {$(
        impl Shorten<$small> for $large {
            #[inline(always)]
            fn low(self) -> $small {
                self as $small
            }
        }
    )*};
}

shorten!(u64 => u32, u128 => u32, u128 => u64, u128 => u128);

/// An extended number can contain each integer that the instructions use.
impl From<i64> for Number<u128> {
    #[inline(always)]
    fn from(value: i64) -> Self {
        Self {
            negative: value < 0,
            characteristic: EXCESS + u128::DIGITS as i32,
            fraction: value.unsigned_abs().into(),
        }
        .normalize()
    }
}

impl Number<u128> {
    /// Returns the magnitude as an integer. If it does not fit in 64 bits, the result is the
    /// maximum 128-bit integer.
    ///
    /// - `rounding`: the rounding method.
    pub fn to_integer(self, rounding: Rounding) -> u128 {
        let number = self.normalize();
        // The number of digits after the point.
        let after = EXCESS + Self::DIGITS - number.characteristic;
        match after {
            // The number has at least 17 digits before the point.
            ..12 => u128::MAX,
            12..=Self::DIGITS => {
                let bits = after as u32 * 4;
                let integer = number.fraction >> bits;
                let rest = number.fraction << (128 - bits);
                integer + u128::from(rounding.increments(self.negative, integer & 1 != 0, rest))
            }
            // The magnitude is less than one sixteenth.
            _ => {
                let rest = u128::from(number.fraction != 0);
                u128::from(rounding.increments(self.negative, false, rest))
            }
        }
    }

    /// The number of digits, as a signed integer.
    const DIGITS: i32 = <u128 as HexFloat>::DIGITS as i32;
}

/// A binary number can contain each hexadecimal number.
impl<F: HexFloat> From<Number<F>> for binary::Number {
    /// Converts a hexadecimal number.
    ///
    /// - `source`: the number. It can have zeros at the left.
    fn from(source: Number<F>) -> Self {
        Self::finite(
            source.negative,
            4 * (source.characteristic - EXCESS) - 1,
            source.fraction.into() << (128 - 4 * F::DIGITS),
        )
    }
}

impl<F: HexFloat> Number<F>
where
    u128: Shorten<F>,
{
    /// Returns the largest number.
    ///
    /// - `negative`: true if the number has a minus sign.
    pub fn largest(negative: bool) -> Self {
        Self { negative, characteristic: 127, fraction: (u128::MAX >> (128 - 4 * F::DIGITS)).low() }
    }

    /// Converts a binary number, and rounds it. The characteristic of the result can be too
    /// small or too large for the format.
    ///
    /// - `source`: the number. It must be finite and not zero.
    /// - `rounding`: the rounding method.
    pub fn from_binary(source: binary::Number, rounding: Rounding) -> (Self, Loss) {
        /// Returns the exponent of sixteen, and the number of zeros at the left of the first
        /// digit. A hexadecimal fraction is less than one.
        fn first_digit(number: binary::Number) -> (i32, u32) {
            let exponent = (number.exponent >> 2) + 1;
            (exponent, (4 * exponent - 1 - number.exponent) as u32)
        }
        let bits = 4 * F::DIGITS;
        let (rounded, loss) = source.keep((bits - first_digit(source).1) as i32, rounding);
        // A carry can add one digit.
        let (exponent, zeros) = first_digit(rounded);
        let fraction = (rounded.significand >> (128 - bits + zeros)).low();
        (Self { negative: source.negative, characteristic: exponent + EXCESS, fraction }, loss)
    }
}

impl<F: HexFloat> Number<F> {
    /// Removes the digits after the point.
    #[inline(always)]
    pub fn integer_part(self) -> Self {
        let before = self.characteristic - EXCESS;
        if before <= 0 {
            return Self::default();
        }
        let after = F::DIGITS.saturating_sub(before as u32) * 4;
        Self { fraction: self.fraction >> after << after, ..self }.normalize()
    }
}

/// Selects what the CPU does if the fraction of a result is zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Significance {
    /// The result is zero. It is not an exception.
    Ignore,
    /// The program mask selects a zero or a significance exception.
    Examine,
}

/// Writes a result to a register. If the characteristic does not fit, the function causes an
/// exception, or it writes zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register of the first operand.
/// - `number`: the result.
/// - `significance`: tells how to process a fraction that is zero.
/// - returns: the condition code of the result, and the exception. The CPU writes the
///   register also if there is an exception.
#[inline(always)]
pub fn complete<A: Arch, F: HexFloat>(
    cpu: &mut Cpu<A>,
    register: Register,
    number: Number<F>,
    significance: Significance,
) -> (u8, Result<(), Trap>) {
    let mask = cpu.psw.program_mask;
    let exception = if number.fraction == F::default() {
        if significance == Significance::Ignore || mask & Psw::SIGNIFICANCE == 0 {
            F::default().write(cpu, register);
            return (0, Ok(()));
        }
        Err(ProgramCode::SIGNIFICANCE.into())
    } else if number.characteristic > 127 {
        Err(ProgramCode::EXPONENT_OVERFLOW.into())
    } else if number.characteristic >= 0 {
        Ok(())
    } else if mask & Psw::EXPONENT_UNDERFLOW == 0 {
        F::default().write(cpu, register);
        return (0, Ok(()));
    } else {
        Err(ProgramCode::EXPONENT_UNDERFLOW.into())
    };
    F::pack(number).write(cpu, register);
    (number.condition(), exception)
}
