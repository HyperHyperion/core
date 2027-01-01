// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Arithmetic with binary (IEEE) floating-point numbers.
//!
//! An instruction does these steps:
//!
//! 1. [`BinaryFloat::unpack`] changes each operand into a [`Number`]. This type is the same
//!    for all sizes.
//! 2. A [`Calculation`] makes the exact result. If the result has more than 128 bits, the
//!    last bit shows that the lost bits are not zero.
//! 3. [`Number::round`] makes the result short, and finds the IEEE exceptions.
//! 4. [`BinaryFloat::pack`] makes the bits of the result.
//!
//! If the host CPU can calculate a correct result, [`calculate`] does not do these steps.

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Neg, Sub};

use super::wide::{self, Wide};
use super::{FloatControl, FloatException, FloatSize, Loss, Rounded, Rounding};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::program::Trap;

/// The high bit of a significand. In a NaN, this bit is one if the NaN is quiet.
const HIGH_BIT: u128 = 1 << 127;

/// The kind of a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Zero.
    Zero,
    /// A number that is not zero.
    Finite,
    /// Infinity.
    Infinity,
    /// Infinity, as the result of a division by zero.
    ZeroDivide,
    /// Not a number.
    Nan,
}

/// A number of any size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number {
    /// The kind of the number.
    pub kind: Kind,
    /// True if the number has a minus sign.
    pub negative: bool,
    /// The exponent of two.
    pub exponent: i32,
    /// The significand. The point is after the high bit, and the high bit of a finite number
    /// is one. In a NaN, this is the fraction.
    pub significand: u128,
}

impl Number {
    /// The result of an operation that is not valid. It is a signaling NaN, and thus
    /// [`round`](Self::round) makes an exception.
    pub const INVALID: Self = Self::of_kind(Kind::Nan, false);

    /// Makes a zero, an infinity, or a NaN.
    ///
    /// - `kind`: the kind of the number.
    /// - `negative`: true if the number has a minus sign.
    #[inline(always)]
    pub const fn of_kind(kind: Kind, negative: bool) -> Self {
        Self { kind, negative, exponent: 0, significand: 0 }
    }

    /// Makes a finite number or a zero.
    ///
    /// - `negative`: true if the number has a minus sign.
    /// - `exponent`: the exponent of two of the high bit of the significand.
    /// - `significand`: the significand. Its high bit can be zero.
    #[inline(always)]
    pub const fn finite(negative: bool, exponent: i32, significand: u128) -> Self {
        if significand == 0 {
            return Self::of_kind(Kind::Zero, negative);
        }
        let zeros = significand.leading_zeros();
        Self {
            kind: Kind::Finite,
            negative,
            exponent: exponent - zeros as i32,
            significand: significand << zeros,
        }
    }

    /// Makes a number from an integer.
    ///
    /// - `negative`: true if the integer is less than zero.
    /// - `magnitude`: the integer without its sign.
    #[inline(always)]
    pub const fn integer(negative: bool, magnitude: u128) -> Self {
        Self::finite(negative, 127, magnitude)
    }

    /// Returns true if this is not a number.
    #[inline(always)]
    pub fn is_nan(self) -> bool {
        self.kind == Kind::Nan
    }

    /// Returns true if this is a signaling NaN.
    #[inline(always)]
    pub fn is_signaling(self) -> bool {
        self.is_nan() && self.significand & HIGH_BIT == 0
    }

    /// Removes the payload of a NaN. A quiet NaN stays quiet.
    pub fn remove_payload(&mut self) {
        self.significand &= HIGH_BIT;
    }

    /// Returns the condition code for the sign: 0 for zero, 1 for a minus sign, 2 for a plus
    /// sign, and 3 for a NaN.
    #[inline(always)]
    pub fn condition(self) -> u8 {
        match self.kind {
            Kind::Zero => 0,
            Kind::Nan => 3,
            _ => 2 - u8::from(self.negative),
        }
    }

    /// Returns one bit that shows the class and the sign. From left to right in a field of 12
    /// bits, the classes are zero, normal, subnormal, infinity, quiet NaN and signaling NaN.
    /// Each class has one bit for the plus sign, and then one bit for the minus sign.
    ///
    /// - `S`: the size of the number.
    pub fn class_bit<S: BinaryFloat>(self) -> u16 {
        let class = match self.kind {
            Kind::Zero => 0,
            Kind::Finite if self.exponent >= S::MIN_EXPONENT => 1,
            Kind::Finite => 2,
            Kind::Nan if self.is_signaling() => 5,
            Kind::Nan => 4,
            _ => 3,
        };
        0x800 >> (2 * class + u16::from(self.negative))
    }

    /// Returns the NaN that is the result, if an operand is a NaN. A signaling NaN has
    /// priority, and then the operand that is first.
    ///
    /// - `operands`: the operands.
    #[inline(always)]
    pub fn select_nan<const N: usize>(operands: [Self; N]) -> Option<Self> {
        let find = |is: fn(Self) -> bool| operands.into_iter().find(|&operand| is(operand));
        find(Self::is_signaling).or_else(|| find(Self::is_nan))
    }

    /// Adds.
    ///
    /// - `other`: the other number.
    /// - `rounding`: the rounding method. It gives the sign if the sum is zero.
    pub fn plus(self, other: Self, rounding: Rounding) -> Self {
        if let Some(nan) = Self::select_nan([self, other]) {
            return nan;
        }
        let same_sign = self.negative == other.negative;
        match (self.kind, other.kind) {
            (Kind::Finite, Kind::Finite) => {}
            (Kind::Infinity, Kind::Infinity) if !same_sign => return Self::INVALID,
            (Kind::Zero, Kind::Zero) if !same_sign => {
                return Self::of_kind(Kind::Zero, rounding == Rounding::TowardMinus);
            }
            (Kind::Infinity, _) | (_, Kind::Zero) => return self,
            _ => return other,
        }
        let key = |number: Self| (number.exponent, number.significand);
        let (large, small) = if key(self) >= key(other) { (self, other) } else { (other, self) };
        let moved = shift_right(small.significand, (large.exponent - small.exponent) as u32);
        if !same_sign {
            let difference = large.significand - moved;
            let negative =
                if difference == 0 { rounding == Rounding::TowardMinus } else { large.negative };
            return Self::finite(negative, large.exponent, difference);
        }
        match large.significand.overflowing_add(moved) {
            (sum, false) => Self { significand: sum, ..large },
            (sum, true) => Self {
                exponent: large.exponent + 1,
                significand: HIGH_BIT | shift_right(sum, 1),
                ..large
            },
        }
    }

    /// Multiplies.
    ///
    /// - `other`: the other number.
    pub fn times(self, other: Self) -> Self {
        if let Some(nan) = Self::select_nan([self, other]) {
            return nan;
        }
        let negative = self.negative != other.negative;
        match (self.kind, other.kind) {
            (Kind::Finite, Kind::Finite) => {}
            (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero) => return Self::INVALID,
            (Kind::Zero, _) | (_, Kind::Zero) => return Self::of_kind(Kind::Zero, negative),
            _ => return Self::of_kind(Kind::Infinity, negative),
        }
        let product = if (self.significand | other.significand) as u64 == 0 {
            (self.significand >> 64) * (other.significand >> 64)
        } else {
            let product = wide::multiply(self.significand, other.significand);
            product.high | u128::from(product.low != 0)
        };
        Self::finite(negative, self.exponent + other.exponent + 1, product)
    }

    /// Divides.
    ///
    /// - `S`: the size of the numbers.
    /// - `divisor`: the other number.
    pub fn divide<S: BinaryFloat>(self, divisor: Self) -> Self {
        if let Some(nan) = Self::select_nan([self, divisor]) {
            return nan;
        }
        let negative = self.negative != divisor.negative;
        match (self.kind, divisor.kind) {
            (Kind::Finite, Kind::Finite) => {}
            (Kind::Zero, Kind::Zero) | (Kind::Infinity, Kind::Infinity) => return Self::INVALID,
            (Kind::Finite, Kind::Zero) => return Self::of_kind(Kind::ZeroDivide, negative),
            (Kind::Infinity, _) => return Self::of_kind(Kind::Infinity, negative),
            _ => return Self::of_kind(Kind::Zero, negative),
        }
        let quotient = if S::PRECISION <= u64::PRECISION {
            // The quotient has 63 or 64 bits, which is sufficient for a long number.
            let (dividend, divisor) = (self.significand >> 1, divisor.significand >> 64);
            (dividend / divisor) << 64 | u128::from(!dividend.is_multiple_of(divisor))
        } else {
            let dividend = Wide { high: self.significand >> 1, low: self.significand << 127 };
            let (quotient, remainder) = wide::divide(dividend, divisor.significand);
            quotient | u128::from(remainder != 0)
        };
        Self::finite(negative, self.exponent - divisor.exponent, quotient)
    }

    /// Calculates the square root.
    ///
    /// - `S`: the size of the number.
    pub fn square_root<S: BinaryFloat>(self) -> Self {
        match self.kind {
            Kind::Nan | Kind::Zero => return self,
            _ if self.negative => return Self::INVALID,
            Kind::Finite => {}
            _ => return self,
        }
        // Make the exponent even. The last bit of the significand is zero.
        let exponent = self.exponent >> 1;
        let value = if self.exponent & 1 == 0 { self.significand >> 1 } else { self.significand };
        let root = if S::PRECISION <= u64::PRECISION {
            // The root has 64 bits, which is sufficient for a long number.
            let root = value.isqrt();
            root << 64 | u128::from(root * root != value)
        } else {
            let root = wide::square_root(Wide { high: value, low: 0 });
            root | u128::from(wide::multiply(root, root) != Wide { high: value, low: 0 })
        };
        Self { exponent, significand: root, ..self }
    }

    /// Keeps the first bits of the significand.
    ///
    /// - `bits`: the number of bits. Zero or less is permitted. Then the result is zero, or
    ///   one unit of the position that is `bits` after the high bit.
    /// - `rounding`: the rounding method.
    #[inline]
    pub fn keep(self, bits: i32, rounding: Rounding) -> (Self, Loss) {
        if bits >= 128 || self.kind != Kind::Finite {
            return (self, Loss::Nothing);
        }
        let (integer, rest) = match bits {
            1.. => (self.significand >> (128 - bits), self.significand << bits),
            0 => (0, self.significand),
            _ => (0, 1),
        };
        if rest == 0 {
            return (self, Loss::Nothing);
        }
        let unit = self.exponent + 1 - bits;
        let increments = rounding.increments(self.negative, integer & 1 != 0, rest);
        let result = Self::finite(self.negative, unit + 127, integer + u128::from(increments));
        (result, if increments { Loss::Incremented } else { Loss::Truncated })
    }

    /// Removes the digits after the point.
    ///
    /// - `rounding`: the rounding method.
    pub fn integer_part(self, rounding: Rounding) -> (Self, Loss) {
        self.keep(self.exponent.saturating_add(1), rounding)
    }

    /// Returns the magnitude of a number that is an integer. If it has more than 128 bits, or
    /// if the number is an infinity or a NaN, the function returns the largest integer.
    pub fn magnitude(self) -> u128 {
        match self.kind {
            Kind::Zero => 0,
            Kind::Finite if self.exponent < 128 => self.significand >> (127 - self.exponent),
            _ => u128::MAX,
        }
    }

    /// Converts the number to an integer.
    ///
    /// If the integer does not fit, the result is the nearest integer that fits. If this is not
    /// a number, the result is the smallest integer. In these conditions, there is an invalid
    /// exception, and the condition code is 3.
    ///
    /// - `control`: the floating-point-control register.
    /// - `options`: the rounding method.
    /// - `bits`: the number of bits in the integer, 1 to 64.
    /// - `is_signed`: true if the integer has a sign.
    pub fn to_integer(
        self,
        control: &mut FloatControl,
        options: RoundingOptions,
        bits: u32,
        is_signed: bool,
    ) -> Result<Converted, Trap> {
        let (integer, mut loss) = self.integer_part(options.method);
        let is_negative = self.negative || self.is_nan();
        let sign = 1_u128 << (bits - 1);
        let limit = match (is_signed, is_negative) {
            (true, true) => sign,
            (true, false) => sign - 1,
            (false, true) => 0,
            (false, false) => 2 * sign - 1,
        };
        let mut condition = self.condition();
        let mut magnitude = integer.magnitude();
        if magnitude > limit {
            control.signal(FloatException::Invalid)?;
            (magnitude, condition, loss) = (limit, 3, Loss::Truncated);
        }
        let bits = magnitude as u64;
        Ok(Converted {
            bits: if is_negative { bits.wrapping_neg() } else { bits },
            condition,
            end: options.signal_loss(control, loss),
        })
    }

    /// Makes the bits of a number that fits without rounding. A signaling NaN causes an
    /// exception.
    ///
    /// - `S`: the size of the result.
    /// - `control`: the floating-point-control register.
    #[inline(always)]
    pub fn pack_exact<S: BinaryFloat>(self, control: &mut FloatControl) -> Result<S, Trap> {
        Ok(S::pack(self.without_signal(control)?))
    }

    /// Changes a signaling NaN to a quiet NaN, and signals the exception.
    ///
    /// - `control`: the floating-point-control register.
    #[inline(always)]
    fn without_signal(mut self, control: &mut FloatControl) -> Result<Self, Trap> {
        if self.is_signaling() {
            control.signal(FloatException::Invalid)?;
            self.significand |= HIGH_BIT;
        }
        Ok(self)
    }

    /// Makes the number short, so that it fits in a register. Finds the IEEE exceptions, and
    /// sets their flags.
    ///
    /// If there is an exception that suppresses the instruction, the function returns an
    /// error.
    ///
    /// - `S`: the size of the result.
    /// - `control`: the floating-point-control register.
    /// - `options`: the rounding method.
    /// - `scale`: the change of the exponent, if an overflow or an underflow causes a program
    ///   interruption.
    pub fn round<S: BinaryFloat>(
        self,
        control: &mut FloatControl,
        options: RoundingOptions,
        scale: i32,
    ) -> Result<Rounded<Self>, Trap> {
        let mut number = self;
        match self.kind {
            Kind::Finite => return Ok(number.round_finite::<S>(control, options, scale)),
            Kind::Nan => number = self.without_signal(control)?,
            Kind::ZeroDivide => {
                control.signal(FloatException::ZeroDivide)?;
                number.kind = Kind::Infinity;
            }
            Kind::Zero | Kind::Infinity => {}
        }
        Ok(Rounded { number, is_scaled: false, trap: None })
    }

    /// Does the work of [`round`](Self::round) for a finite number.
    fn round_finite<S: BinaryFloat>(
        mut self,
        control: &mut FloatControl,
        options: RoundingOptions,
        scale: i32,
    ) -> Rounded<Self> {
        use FloatException::{Inexact, Overflow, Underflow};

        let is_tiny = self.exponent < S::MIN_EXPONENT;
        let scales_up = is_tiny && control.traps(Underflow);
        let mut bits = S::PRECISION as i32;
        if scales_up {
            self.exponent += scale;
        } else if is_tiny {
            bits -= S::MIN_EXPONENT - self.exponent;
        }
        let (mut number, loss) = self.keep(bits, options.method);
        let mut is_inexact = loss != Loss::Nothing;
        let mut code = loss.exception_code(0);

        if scales_up {
            code = loss.exception_code(Underflow as u8);
        } else if is_tiny && is_inexact {
            control.set_flag(Underflow);
        }
        // An exponent that the CPU increased can also be too large, if the result goes to a
        // register of a larger size.
        let is_large = number.exponent > S::MAX_EXPONENT && !scales_up;
        let scales_down = is_large && control.traps(Overflow);
        if scales_down {
            number.exponent -= scale;
            code = loss.exception_code(Overflow as u8);
        } else if is_large {
            control.set_flag(Overflow);
            let is_infinity = options.method.increments(self.negative, true, u128::MAX);
            number = if is_infinity {
                Self::of_kind(Kind::Infinity, self.negative)
            } else {
                S::largest(self.negative)
            };
            is_inexact = true;
            let loss = if is_infinity { Loss::Incremented } else { Loss::Truncated };
            code = loss.exception_code(0);
        }

        is_inexact &= options.reports_inexact;
        let is_scaled = scales_up || scales_down;
        let traps = is_scaled || is_inexact && control.traps(Inexact);
        if is_inexact && !traps {
            control.set_flag(Inexact);
        }
        Rounded { number, is_scaled, trap: traps.then(|| Trap::data(code)) }
    }
}

impl Neg for Number {
    type Output = Self;

    /// Changes the sign. A NaN keeps its sign.
    #[inline(always)]
    fn neg(self) -> Self {
        Self { negative: self.negative != (self.kind != Kind::Nan), ..self }
    }
}

/// Shifts an integer to the right. If lost bits are not zero, the last bit of the result is
/// one.
///
/// - `value`: the integer.
/// - `count`: the number of bits.
#[inline(always)]
fn shift_right(value: u128, count: u32) -> u128 {
    if count > 127 {
        return u128::from(value != 0);
    }
    let result = value >> count;
    result | u128::from(result << count != value)
}

/// How an instruction rounds its result.
#[derive(Clone, Copy, Debug)]
pub struct RoundingOptions {
    /// The rounding method.
    pub method: Rounding,
    /// True if a rounded result causes the inexact exception.
    pub reports_inexact: bool,
}

impl RoundingOptions {
    /// Signals the inexact exception, if a result lost digits.
    ///
    /// - `control`: the floating-point-control register.
    /// - `loss`: the digits that the result does not contain.
    pub fn signal_loss(self, control: &mut FloatControl, loss: Loss) -> Result<(), Trap> {
        if loss == Loss::Nothing || !self.reports_inexact {
            return Ok(());
        }
        control
            .signal(FloatException::Inexact)
            .map_err(|trap| Trap { data: loss.exception_code(0), ..trap })
    }
}

/// An integer that the CPU made from a number.
#[derive(Clone, Copy, Debug)]
pub struct Converted {
    /// The low bits of the integer. The instruction ignores the bits that do not fit.
    pub bits: u64,
    /// The condition code.
    pub condition: u8,
    /// The program interruption that occurs after the CPU writes the result.
    pub end: Result<(), Trap>,
}

impl From<Rounding> for RoundingOptions {
    /// Makes the options for an instruction that reports an inexact result.
    ///
    /// - `method`: the rounding method.
    #[inline(always)]
    fn from(method: Rounding) -> Self {
        Self { method, reports_inexact: true }
    }
}

/// The size of a binary number.
pub trait BinaryFloat: FloatSize + Into<u128> {
    /// The number of bits in the register.
    const BITS: u32;
    /// The number of bits in the significand. One of them is not in the register.
    const PRECISION: u32;
    /// The largest exponent. It is also the number that the CPU adds to the exponent in the
    /// register.
    const MAX_EXPONENT: i32 = (1 << (Self::BITS - Self::PRECISION - 1)) - 1;
    /// The smallest exponent of a normal number.
    const MIN_EXPONENT: i32 = 1 - Self::MAX_EXPONENT;
    /// The change of the exponent, if an overflow or an underflow in an arithmetic
    /// instruction causes a program interruption.
    const ARITHMETIC_SCALE: i32 = (Self::MAX_EXPONENT + 1) / 2 * 3;
    /// The same value, for an instruction that makes a number of this size shorter.
    const SHORTENING_SCALE: i32 = (Self::MAX_EXPONENT + 1) / 2;

    /// Returns the low bits of an integer.
    ///
    /// - `bits`: the integer.
    fn truncate(bits: u128) -> Self;

    /// True if the host CPU can calculate with numbers of this size.
    const HAS_HOST: bool;

    /// Calculates on the host CPU. Returns the result, and true if it is correct.
    ///
    /// The result is correct if it is a normal number. A result with the smallest exponent
    /// is possibly the result of an underflow.
    ///
    /// - `C`: the calculation.
    /// - `operands`: the bits of the operands.
    fn on_host<C: Calculation<N>, const N: usize>(operands: [Self; N]) -> (Self, bool);

    /// Compares with another number. Returns `None` if one of them is a NaN.
    ///
    /// - `other`: the bits of the other number.
    #[inline(always)]
    fn order(self, other: Self) -> Option<Ordering> {
        compare(self.unpack(), other.unpack())
    }

    /// Returns the largest finite number.
    ///
    /// - `negative`: true if the number has a minus sign.
    fn largest(negative: bool) -> Number {
        let significand = u128::MAX << (128 - Self::PRECISION);
        Number { kind: Kind::Finite, negative, exponent: Self::MAX_EXPONENT, significand }
    }

    /// Divides the bits of a number into its parts.
    #[inline(always)]
    fn unpack(self) -> Number {
        let exponent_bits = Self::BITS - Self::PRECISION;
        let bits = self.into() << (128 - Self::BITS);
        let negative = bits & HIGH_BIT != 0;
        let field = (bits << 1 >> (128 - exponent_bits)) as i32;
        let fraction = bits << (1 + exponent_bits);
        if field == 2 * Self::MAX_EXPONENT + 1 {
            let kind = if fraction == 0 { Kind::Infinity } else { Kind::Nan };
            return Number { kind, negative, exponent: 0, significand: fraction };
        }
        if field == 0 {
            return Number::finite(negative, Self::MIN_EXPONENT - 1, fraction);
        }
        Number {
            kind: Kind::Finite,
            negative,
            exponent: field - Self::MAX_EXPONENT,
            significand: HIGH_BIT | fraction >> 1,
        }
    }

    /// Makes the bits of a number.
    ///
    /// - `number`: the number. Its exponent must be permitted for this size, and the bits
    ///   that do not fit must be zero. Only a NaN can have more bits.
    #[inline(always)]
    fn pack(number: Number) -> Self {
        let exponent_bits = Self::BITS - Self::PRECISION;
        let (field, fraction) = match number.kind {
            Kind::Zero => (0, 0),
            Kind::Finite if number.exponent < Self::MIN_EXPONENT => {
                (0, number.significand >> (Self::MIN_EXPONENT - 1 - number.exponent))
            }
            Kind::Finite => (number.exponent + Self::MAX_EXPONENT, number.significand << 1),
            _ => (2 * Self::MAX_EXPONENT + 1, number.significand),
        };
        let bits = u128::from(number.negative) << 127
            | (field as u128) << (127 - exponent_bits)
            | fraction >> (1 + exponent_bits);
        Self::truncate(bits >> (128 - Self::BITS))
    }
}

/// Implements [`BinaryFloat`] for a size that the host CPU also has.
macro_rules! binary_float {
    ($($size:ty, $host:ty, $precision:literal;)*) => {$(
        impl BinaryFloat for $size {
            const BITS: u32 = <$size>::BITS;
            const PRECISION: u32 = $precision;
            const HAS_HOST: bool = true;

            #[inline(always)]
            fn truncate(bits: u128) -> Self {
                bits as Self
            }

            #[inline(always)]
            fn on_host<C: Calculation<N>, const N: usize>(operands: [Self; N]) -> (Self, bool) {
                // The smallest number with the exponent field 2, and the infinity. The left
                // shift removes the sign.
                const SMALLEST: $size = 2 << $precision;
                const INFINITY: $size = <$size>::MAX << $precision;
                let result = C::host(operands.map(<$host>::from_bits)).to_bits();
                let magnitude = result << 1;
                (result, magnitude.wrapping_sub(SMALLEST) < INFINITY - SMALLEST)
            }

            #[inline(always)]
            fn order(self, other: Self) -> Option<Ordering> {
                <$host>::from_bits(self).partial_cmp(&<$host>::from_bits(other))
            }
        }
    )*};
}

binary_float! {
    u32, f32, 24;
    u64, f64, 53;
}

impl BinaryFloat for u128 {
    const BITS: u32 = 128;
    const PRECISION: u32 = 113;
    const HAS_HOST: bool = false;

    #[inline(always)]
    fn truncate(bits: u128) -> Self {
        bits
    }

    /// The host CPU cannot calculate with extended numbers.
    #[inline(always)]
    fn on_host<C: Calculation<N>, const N: usize>(_operands: [Self; N]) -> (Self, bool) {
        (0, false)
    }
}

/// A type of the host CPU, for short or long numbers.
pub trait HostFloat:
    Copy
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
{
    /// Calculates the square root.
    fn square_root(self) -> Self;

    /// Multiplies and then adds, and rounds only one time.
    ///
    /// - `factor`: the other factor.
    /// - `addend`: the number to add.
    fn multiply_add(self, factor: Self, addend: Self) -> Self;
}

/// Implements [`HostFloat`].
macro_rules! host_float {
    ($($host:ty),*) => {$(
        impl HostFloat for $host {
            #[inline(always)]
            fn square_root(self) -> Self {
                self.sqrt()
            }

            #[inline(always)]
            fn multiply_add(self, factor: Self, addend: Self) -> Self {
                self.mul_add(factor, addend)
            }
        }
    )*};
}

host_float!(f32, f64);

/// An arithmetic operation with `N` operands.
pub trait Calculation<const N: usize>: 'static {
    /// Calculates the exact result.
    ///
    /// - `S`: the size of the numbers.
    /// - `operands`: the operands.
    /// - `rounding`: the rounding method. It gives the sign of a sum that is zero.
    fn exact<S: BinaryFloat>(operands: [Number; N], rounding: Rounding) -> Number;

    /// Calculates on the host CPU, and rounds to the nearest number.
    ///
    /// - `operands`: the operands.
    fn host<H: HostFloat>(operands: [H; N]) -> H;
}

/// Defines arithmetic operations.
macro_rules! calculations {
    ($(
        $(#[$attribute:meta])*
        $name:ident[$count:literal]($($operand:ident),*), |$rounding:pat_param| $exact:expr, $host:expr;
    )*) => {$(
        $(#[$attribute])*
        pub struct $name;

        impl Calculation<$count> for $name {
            #[inline(always)]
            fn exact<S: BinaryFloat>([$($operand),*]: [Number; $count], $rounding: Rounding) -> Number {
                $exact
            }

            #[inline(always)]
            fn host<H: HostFloat>([$($operand),*]: [H; $count]) -> H {
                $host
            }
        }
    )*};
}

calculations! {
    /// Adds the second operand to the first operand.
    Sum[2](a, b), |rounding| a.plus(b, rounding), a + b;
    /// Subtracts the second operand from the first operand.
    Difference[2](a, b), |rounding| a.plus(-b, rounding), a - b;
    /// Multiplies.
    Product[2](a, b), |_| a.times(b), a * b;
    /// Divides the first operand by the second operand.
    Quotient[2](a, b), |_| a.divide::<S>(b), a / b;
    /// Calculates the square root.
    SquareRoot[1](a), |_| a.square_root::<S>(), a.square_root();
    /// Multiplies the second and the third operand, and adds the first operand.
    SumOfProduct[3](a, b, c), |rounding| multiply_add(a, b, c, rounding), b.multiply_add(c, a);
    /// Multiplies the second and the third operand, and subtracts the first operand.
    DifferenceOfProduct[3](a, b, c), |rounding| multiply_add(-a, b, c, rounding),
        b.multiply_add(c, -a);
}

/// Multiplies and then adds.
///
/// - `addend`: the number to add.
/// - `first`, `second`: the numbers to multiply.
/// - `rounding`: the rounding method. It gives the sign of a sum that is zero.
fn multiply_add(addend: Number, first: Number, second: Number, rounding: Rounding) -> Number {
    first.times(second).plus(addend, rounding)
}

/// Compares two numbers. Returns `None` if one of them is a NaN.
///
/// - `first`, `second`: the numbers.
pub fn compare(first: Number, second: Number) -> Option<Ordering> {
    // Zero has the smallest key, and infinity has the largest key. The sign of zero has no
    // effect.
    let key = |number: Number| match number.kind {
        Kind::Zero => (0, 0, 0),
        Kind::Finite => (1, number.exponent, number.significand),
        _ => (2, 0, 0),
    };
    if first.is_nan() || second.is_nan() {
        return None;
    }
    let (a, b) = (key(first), key(second));
    Some(match (first.negative && a.0 != 0, second.negative && b.0 != 0) {
        (false, false) => a.cmp(&b),
        (true, true) => b.cmp(&a),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    })
}

/// Compares two numbers. A signaling NaN causes an exception. Returns `None` if a number is a
/// NaN.
///
/// - `S`: the size of the numbers.
/// - `control`: the floating-point-control register.
/// - `numbers`: the bits of the numbers.
/// - `signals_quiet`: true if a quiet NaN also causes an exception.
#[inline]
pub fn compare_and_signal<S: BinaryFloat>(
    control: &mut FloatControl,
    numbers: [S; 2],
    signals_quiet: bool,
) -> Result<Option<Ordering>, Trap> {
    let order = numbers[0].order(numbers[1]);
    if order.is_none()
        && (signals_quiet || numbers.iter().any(|number| number.unpack().is_signaling()))
    {
        control.signal(FloatException::Invalid)?;
    }
    Ok(order)
}

/// Returns the condition code of a comparison.
///
/// - `order`: the result of [`compare`].
#[inline(always)]
pub const fn condition_of(order: Option<Ordering>) -> u8 {
    match order {
        Some(Ordering::Equal) => 0,
        Some(Ordering::Less) => 1,
        Some(Ordering::Greater) => 2,
        None => 3,
    }
}

/// Calculates, and writes the result to a register. Returns the condition code, and the
/// program interruption that occurs after the CPU wrote the result.
///
/// - `C`: the calculation.
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register of the result.
/// - `operands`: the bits of the operands.
#[inline(always)]
pub fn calculate<A: Arch, S: BinaryFloat, C: Calculation<N>, const N: usize>(
    cpu: &mut Cpu<A>,
    register: Register,
    operands: [S; N],
) -> Result<(u8, Result<(), Trap>), Trap> {
    if S::HAS_HOST
        && cpu.float_control.permits_host_arithmetic()
        && let (result, true) = S::on_host::<C, N>(operands)
    {
        result.write(cpu, register);
        let is_negative = result.into() >> (S::BITS - 1) != 0;
        return Ok((2 - u8::from(is_negative), Ok(())));
    }
    calculate_exactly::<A, S, C, N>(cpu, register, operands)
}

/// Does the work of [`calculate`] without the host CPU.
#[inline(never)]
fn calculate_exactly<A: Arch, S: BinaryFloat, C: Calculation<N>, const N: usize>(
    cpu: &mut Cpu<A>,
    register: Register,
    operands: [S; N],
) -> Result<(u8, Result<(), Trap>), Trap> {
    let rounding = cpu.float_control.binary_rounding();
    let exact = C::exact::<S>(operands.map(S::unpack), rounding);
    let result = exact.round::<S>(&mut cpu.float_control, rounding.into(), S::ARITHMETIC_SCALE)?;
    S::pack(result.number).write(cpu, register);
    Ok((result.number.condition(), result.end()))
}
