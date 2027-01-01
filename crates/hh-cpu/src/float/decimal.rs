// SPDX-License-Identifier: QPL-1.0

//! Arithmetic with decimal floating-point numbers.
//!
//! The value of a number is its coefficient multiplied by a power of ten. Many pairs of a
//! coefficient and an exponent have the same value, and each operation has a rule for the
//! exponent that it prefers.
//!
//! An instruction does these steps:
//!
//! 1. [`DecimalFloat::unpack`] changes each operand into a [`Number`]. This type is the same
//!    for all sizes. The coefficient is a binary integer.
//! 2. A [`Calculation`] makes an [`Exact`] result. If the result has too many digits, one
//!    more digit shows that the lost digits are not zero.
//! 3. [`Exact::round`] makes the result short, selects the exponent, and finds the IEEE
//!    exceptions.
//! 4. [`DecimalFloat::pack`] makes the bits of the result.
//!
//! Hyperion does the arithmetic with a library that it receives in binary form. Thus this
//! module is not a translation.

use std::cmp::Ordering;
use std::ops::Neg;

use super::wide::{self, Wide};
use super::{FloatControl, FloatException, FloatSize, Loss, Rounded, Rounding};
use crate::program::Trap;

/// The powers of ten that have 128 bits or less.
const POWERS: [u128; 39] = {
    let mut powers = [1; 39];
    let mut index = 1;
    while index < powers.len() {
        powers[index] = powers[index - 1] * 10;
        index += 1;
    }
    powers
};

/// The number of digits that two halves of an extended number exchange.
const HALF_DIGITS: u32 = 34;

/// The value of each group of ten bits. A group contains three digits.
const GROUP_VALUES: [u16; 1024] = {
    let mut values = [0; 1024];
    let mut group = 0;
    while group < values.len() {
        values[group] = group_value(group as u16);
        group += 1;
    }
    values
};

/// The group of ten bits for each number with three digits.
const GROUPS: [u16; 1000] = {
    let mut groups = [0; 1000];
    // Some numbers have four groups. The smallest group is the correct one for a result, and
    // thus it must be the last one that the loop writes.
    let mut group = GROUP_VALUES.len();
    while group > 0 {
        group -= 1;
        groups[GROUP_VALUES[group] as usize] = group as u16;
    }
    groups
};

/// Decodes a group of ten bits.
///
/// - `group`: the group. In the comments, its bits are `pqr stu v wxy`.
const fn group_value(group: u16) -> u16 {
    /// Makes the digit 8 or 9. It needs only one bit of the group: r, u or y.
    const fn large(bits: u16) -> u16 {
        8 + (bits & 1)
    }

    /// Makes a digit of 0 to 7 that has its two high bits in the place of a different digit.
    const fn small(high: u16, low: u16) -> u16 {
        high & 6 | low & 1
    }

    let (pqr, stu, wxy) = (group >> 7, group >> 4 & 7, group & 7);
    let digits = match (group >> 3 & 1, wxy >> 1, stu >> 1) {
        (0, ..) => (pqr, stu, wxy),
        (_, 0, _) => (pqr, stu, large(wxy)),
        (_, 1, _) => (pqr, large(stu), small(stu, wxy)),
        (_, 2, _) => (large(pqr), stu, small(pqr, wxy)),
        (_, _, 0) => (large(pqr), large(stu), small(pqr, wxy)),
        (_, _, 1) => (large(pqr), small(pqr, stu), large(wxy)),
        (_, _, 2) => (pqr, large(stu), large(wxy)),
        _ => (large(pqr), large(stu), large(wxy)),
    };
    digits.0 * 100 + digits.1 * 10 + digits.2
}

/// The kind of a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A number, which can be zero.
    Finite,
    /// Infinity.
    Infinity,
    /// Infinity, as the result of a division by zero.
    ZeroDivide,
    /// Not a number.
    QuietNan,
    /// Not a number. An operation with this operand causes an exception.
    SignalingNan,
}

/// A number of any size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number {
    /// The kind of the number.
    pub kind: Kind,
    /// True if the number has a minus sign.
    pub negative: bool,
    /// The exponent of ten.
    pub exponent: i32,
    /// The coefficient. If the number is not finite, this is the payload.
    pub coefficient: u128,
}

impl Number {
    /// The result of an operation that is not valid. [`Exact::round`] makes an exception.
    pub const INVALID: Self = Self::of_kind(Kind::SignalingNan, false);

    /// Makes an infinity or a NaN.
    ///
    /// - `kind`: the kind of the number.
    /// - `negative`: true if the number has a minus sign.
    pub const fn of_kind(kind: Kind, negative: bool) -> Self {
        Self { kind, negative, exponent: 0, coefficient: 0 }
    }

    /// Makes a finite number.
    ///
    /// - `negative`: true if the number has a minus sign.
    /// - `coefficient`: the coefficient.
    /// - `exponent`: the exponent of ten.
    pub const fn finite(negative: bool, coefficient: u128, exponent: i32) -> Self {
        Self { kind: Kind::Finite, negative, exponent, coefficient }
    }

    /// Returns true if the number is finite.
    pub fn is_finite(self) -> bool {
        self.kind == Kind::Finite
    }

    /// Returns true if the number is zero.
    pub fn is_zero(self) -> bool {
        self.is_finite() && self.coefficient == 0
    }

    /// Returns true if this is not a number.
    pub fn is_nan(self) -> bool {
        matches!(self.kind, Kind::QuietNan | Kind::SignalingNan)
    }

    /// Returns the condition code: 0 for zero, 1 for less than zero, 2 for more than zero and
    /// 3 if this is not a number.
    pub fn condition(self) -> u8 {
        match self.kind {
            _ if self.is_nan() => 3,
            Kind::Finite if self.coefficient == 0 => 0,
            _ => 2 - u8::from(self.negative),
        }
    }

    /// Returns the number of digits without the zeros on the left.
    pub fn digit_count(self) -> i32 {
        digit_count(self.coefficient) as i32
    }

    /// Returns the exponent of the first digit that is not zero.
    fn high_exponent(self) -> i32 {
        self.exponent + self.digit_count() - 1
    }

    /// Returns the NaN that is the result, if an operand is a NaN. A signaling NaN has
    /// priority, and then the operand that is first.
    ///
    /// - `operands`: the operands.
    pub fn select_nan(operands: [Self; 2]) -> Option<Self> {
        let find = |is: fn(Self) -> bool| operands.into_iter().find(|&operand| is(operand));
        find(|number| number.kind == Kind::SignalingNan).or_else(|| find(Self::is_nan))
    }

    /// Changes an operand that is not finite into a result.
    ///
    /// - `control`: the floating-point-control register. A signaling NaN causes an exception.
    pub fn quiet(self, control: &mut FloatControl) -> Result<Self, Trap> {
        match self.kind {
            Kind::SignalingNan => {
                control.signal(FloatException::Invalid)?;
                Ok(Self { kind: Kind::QuietNan, ..self })
            }
            Kind::ZeroDivide => {
                control.signal(FloatException::ZeroDivide)?;
                Ok(Self { kind: Kind::Infinity, ..self })
            }
            Kind::Infinity => Ok(Self { coefficient: 0, ..self }),
            Kind::Finite | Kind::QuietNan => Ok(self),
        }
    }

    /// Adds.
    ///
    /// - `S`: the size of the result.
    /// - `other`: the other number.
    /// - `method`: the rounding method. It gives the sign if the sum is zero.
    fn plus<S: DecimalFloat>(self, other: Self, method: Rounding) -> Exact {
        if let Some(nan) = Self::select_nan([self, other]) {
            return nan.into();
        }
        match (self.is_finite(), other.is_finite()) {
            (false, false) if self.negative != other.negative => return Self::INVALID.into(),
            (false, _) => return self.into(),
            (true, false) => return other.into(),
            (true, true) => {}
        }
        let preferred = self.exponent.min(other.exponent);
        let same_sign = self.negative == other.negative;
        let zero_sign = if same_sign { self.negative } else { method == Rounding::TowardMinus };
        match (self.coefficient, other.coefficient) {
            (0, 0) => return Exact::new(Self::finite(zero_sign, 0, preferred), preferred),
            (_, 0) => return Exact::new(self, preferred),
            (0, _) => return Exact::new(other, preferred),
            _ => {}
        }

        // Give the two numbers the same exponent. First move the digits of the number with
        // the larger exponent to the left, as far as the result can use them.
        let (large, small) =
            if self.exponent >= other.exponent { (self, other) } else { (other, self) };
        let distance = (large.exponent - small.exponent) as u32;
        let space = S::PRECISION + 2 - digit_count(large.coefficient);
        let left = distance.min(space);
        let mut exponent = large.exponent - left as i32;
        let mut first = large.coefficient * POWERS[left as usize];
        let mut second = small.coefficient;
        if distance > left {
            // The other number loses digits. They only have an effect on the rounding.
            second = with_sticky_digit(divide_by_power(second, distance - left));
            first *= 10;
            exponent -= 1;
        }
        let (negative, coefficient) = match first.cmp(&second) {
            _ if same_sign => (self.negative, first + second),
            Ordering::Greater => (large.negative, first - second),
            Ordering::Less => (small.negative, second - first),
            Ordering::Equal => (zero_sign, 0),
        };
        Exact::new(Self::finite(negative, coefficient, exponent), preferred)
    }

    /// Multiplies.
    ///
    /// - `other`: the other number.
    fn times(self, other: Self) -> Exact {
        if let Some(nan) = Self::select_nan([self, other]) {
            return nan.into();
        }
        let negative = self.negative != other.negative;
        if !self.is_finite() || !other.is_finite() {
            let has_zero = self.is_zero() || other.is_zero();
            return if has_zero { Self::INVALID } else { Self::of_kind(Kind::Infinity, negative) }
                .into();
        }
        let preferred = self.exponent + other.exponent;
        let (coefficient, lost) = if (self.coefficient | other.coefficient) >> 64 == 0 {
            (self.coefficient * other.coefficient, 0)
        } else {
            shorten(wide::multiply(self.coefficient, other.coefficient))
        };
        Exact::new(Self::finite(negative, coefficient, preferred + lost), preferred)
    }

    /// Divides.
    ///
    /// - `S`: the size of the result.
    /// - `divisor`: the other number.
    fn divided_by<S: DecimalFloat>(self, divisor: Self) -> Exact {
        if let Some(nan) = Self::select_nan([self, divisor]) {
            return nan.into();
        }
        let negative = self.negative != divisor.negative;
        match (self.is_finite(), divisor.is_finite()) {
            (false, false) => return Self::INVALID.into(),
            (false, true) => return Self::of_kind(Kind::Infinity, negative).into(),
            (true, false) => {
                // The result has the smallest exponent. No operation prefers it.
                let zero = Self::finite(negative, 0, S::MIN_EXPONENT);
                return Exact { rule: QuantumRule::Quotient, ..Exact::new(zero, i32::MIN / 2) };
            }
            (true, true) => {}
        }
        if divisor.is_zero() {
            let result = if self.is_zero() {
                Self::INVALID
            } else {
                Self::of_kind(Kind::ZeroDivide, negative)
            };
            return result.into();
        }

        let preferred = self.exponent - divisor.exponent;
        let (mut coefficient, rest) = divide(self.coefficient, divisor.coefficient);
        let mut exponent = preferred;
        if rest != 0 {
            // The quotient has two digits more than the result, or three.
            let digits = S::PRECISION + 2 + digit_count(divisor.coefficient);
            let count = digits - digit_count(self.coefficient);
            let (quotient, rest) = divide_moved(self.coefficient, count, divisor.coefficient);
            exponent -= count as i32;
            coefficient = quotient;
            if rest != 0 {
                coefficient = with_sticky_digit((quotient, rest));
                exponent -= 1;
            }
        }
        let number = Self::finite(negative, coefficient, exponent);
        Exact { rule: QuantumRule::Quotient, ..Exact::new(number, preferred) }
    }

    /// Removes the digits after the decimal point. The number must be finite.
    ///
    /// - `method`: the rounding method.
    pub fn integer_part(self, method: Rounding) -> (Self, Loss) {
        if self.exponent >= 0 { (self, Loss::Nothing) } else { self.with_exponent(0, method) }
    }

    /// Returns the magnitude of an integer. If it is too large for the result, the result is
    /// the largest number.
    pub fn magnitude(self) -> u128 {
        if self.is_zero() {
            return 0;
        }
        let power = POWERS.get(self.exponent as usize).copied();
        power.and_then(|power| self.coefficient.checked_mul(power)).unwrap_or(u128::MAX)
    }

    /// Changes the exponent to a larger one, and rounds the coefficient.
    ///
    /// - `exponent`: the new exponent.
    /// - `method`: the rounding method.
    fn with_exponent(self, exponent: i32, method: Rounding) -> (Self, Loss) {
        let count = (exponent - self.exponent) as u32;
        let (coefficient, loss) = drop_digits(self.coefficient, count, method, self.negative);
        (Self { coefficient, exponent, ..self }, loss)
    }

    /// Gives a number the exponent of a different number. Returns no number if the
    /// coefficient does not fit. The two numbers must be finite.
    ///
    /// - `S`: the size of the result.
    /// - `exponent`: the exponent that the result must have.
    /// - `method`: the rounding method.
    pub fn quantize<S: DecimalFloat>(
        self,
        exponent: i32,
        method: Rounding,
    ) -> Option<(Self, Loss)> {
        if exponent >= self.exponent {
            return Some(self.with_exponent(exponent, method));
        }
        let count = self.exponent - exponent;
        if self.coefficient == 0 {
            return Some((Self { exponent, ..self }, Loss::Nothing));
        }
        (count + self.digit_count() <= S::PRECISION as i32).then(|| {
            let coefficient = self.coefficient * POWERS[count as usize];
            (Self { coefficient, exponent, ..self }, Loss::Nothing)
        })
    }

    /// Rounds a number to a given number of digits. Returns no number if the exponent of the
    /// result is too large. The number must be finite.
    ///
    /// - `S`: the size of the result.
    /// - `digits`: the number of digits. Zero does not change the number.
    /// - `method`: the rounding method.
    pub fn with_digits<S: DecimalFloat>(
        self,
        digits: i32,
        method: Rounding,
    ) -> Option<(Self, Loss)> {
        let count = self.digit_count() - digits;
        if digits == 0 || count <= 0 {
            return Some((self, Loss::Nothing));
        }
        let (mut number, loss) = self.with_exponent(self.exponent + count, method);
        number.remove_carry(digits);
        (number.exponent <= S::MAX_EXPONENT).then_some((number, loss))
    }

    /// Returns the exponent of the first digit, after the CPU rounds the number. There is no
    /// limit for the exponent. The number must be finite.
    ///
    /// - `S`: the size of the result.
    /// - `method`: the rounding method.
    pub fn rounded_exponent<S: DecimalFloat>(self, method: Rounding) -> i32 {
        let digits = S::PRECISION as i32;
        let excess = (self.digit_count() - digits).max(0);
        let (mut number, _) = self.with_exponent(self.exponent + excess, method);
        number.remove_carry(digits);
        number.high_exponent()
    }

    /// Moves the digits. The exponent does not change.
    ///
    /// - `S`: the size of the number. A digit that goes out of it is lost.
    /// - `LEFT`: true to move the digits to the left.
    /// - `count`: the number of places.
    pub fn shifted<S: DecimalFloat, const LEFT: bool>(self, count: u32) -> Self {
        // A number that is not finite does not have the first digit.
        let digits = S::PRECISION - u32::from(!self.is_finite());
        let coefficient = if count >= digits {
            0
        } else if LEFT {
            self.last_digits(digits - count).0 * POWERS[count as usize]
        } else {
            divide_by_power(self.coefficient, count).0
        };
        Self { coefficient, ..self }
    }

    /// Returns the last digits of the coefficient, and true if the other digits are not zero.
    ///
    /// - `count`: the number of digits.
    pub fn last_digits(self, count: u32) -> (u128, bool) {
        let (lost, kept) = divide_by_power(self.coefficient, count);
        (kept, lost != 0)
    }

    /// Returns true if the number is not zero, and is smaller than the smallest number that
    /// can have all digits. The number must be finite.
    ///
    /// - `S`: the size of the number.
    pub fn is_subnormal<S: DecimalFloat>(self) -> bool {
        !self.is_zero() && self.high_exponent() < S::MIN_EXPONENT + S::PRECISION as i32 - 1
    }

    /// Removes the last digit if a carry made the coefficient too long. Then the last digit
    /// is zero.
    ///
    /// - `digits`: the maximum number of digits.
    fn remove_carry(&mut self, digits: i32) {
        if self.coefficient == POWERS[digits as usize] {
            self.coefficient = POWERS[digits as usize - 1];
            self.exponent += 1;
        }
    }

    /// Changes the exponent without a change of the value. The result has the exponent that
    /// is nearest to the preferred one.
    ///
    /// - `preferred`: the preferred exponent.
    /// - `digits`: the maximum number of digits.
    fn with_nearest_exponent(&mut self, preferred: i32, digits: u32) {
        if preferred <= self.exponent {
            let space = digits.saturating_sub(digit_count(self.coefficient));
            let count = space.min((self.exponent - preferred) as u32);
            self.coefficient *= POWERS[count as usize];
            self.exponent -= count as i32;
            return;
        }
        // Remove zeros on the right: first 32 of them, and then 16, 8, 4, 2 and 1.
        for count in [32, 16, 8, 4, 2, 1] {
            if count > preferred - self.exponent {
                continue;
            }
            let (coefficient, rest) = divide_by_power(self.coefficient, count as u32);
            if rest == 0 {
                self.coefficient = coefficient;
                self.exponent += count;
            }
        }
    }
}

impl Neg for Number {
    type Output = Self;

    /// Changes the sign. A NaN keeps its sign.
    fn neg(self) -> Self {
        Self { negative: self.negative != !self.is_nan(), ..self }
    }
}

/// Returns the number of digits without the zeros on the left. The result for zero is zero.
///
/// - `value`: the number.
fn digit_count(value: u128) -> u32 {
    // 1233 / 4096 is the logarithm of 2. The estimate is correct or is too small by one.
    let estimate = ((u128::BITS - value.leading_zeros()) * 1233) >> 12;
    estimate + u32::from(value >= POWERS[estimate as usize])
}

/// Divides. Returns the quotient and the remainder.
///
/// - `dividend`, `divisor`: the numbers.
fn divide(dividend: u128, divisor: u128) -> (u128, u128) {
    // A division of 64 bits is much faster.
    if let (Ok(dividend), Ok(divisor)) = (u64::try_from(dividend), u64::try_from(divisor)) {
        return ((dividend / divisor).into(), (dividend % divisor).into());
    }
    (dividend / divisor, dividend % divisor)
}

/// Divides by a power of ten. Returns the quotient and the remainder.
///
/// - `value`: the dividend.
/// - `count`: the exponent of the divisor.
fn divide_by_power(value: u128, count: u32) -> (u128, u128) {
    POWERS.get(count as usize).map_or((0, value), |&power| divide(value, power))
}

/// Divides, after it writes zeros on the right of the dividend. Returns the quotient and the
/// remainder.
///
/// - `dividend`: the dividend. It must not be zero.
/// - `count`: the number of zeros.
/// - `divisor`: the divisor. The quotient must have 128 bits or less.
fn divide_moved(dividend: u128, count: u32, divisor: u128) -> (u128, u128) {
    let space = POWERS.len() as u32 - 1 - digit_count(dividend);
    if count <= space {
        return divide(dividend * POWERS[count as usize], divisor);
    }
    let moved = dividend * POWERS[space as usize];
    wide::divide(wide::multiply(moved, POWERS[(count - space) as usize]), divisor)
}

/// Writes one more digit after a quotient. The digit shows that the remainder is not zero.
///
/// - `quotient`, `rest`: the quotient and the remainder.
fn with_sticky_digit((quotient, rest): (u128, u128)) -> u128 {
    quotient * 10 + u128::from(rest != 0)
}

/// Makes a product of 256 bits short. It keeps 37 digits, and then one digit can show that the
/// lost digits are not zero. Returns the digits, and the number of lost digits.
///
/// - `product`: the product of two numbers of 34 digits or less.
fn shorten(product: Wide) -> (u128, i32) {
    const KEPT: u32 = 37;
    let (left, right) = wide::divide(product, POWERS[HALF_DIGITS as usize]);
    if left == 0 {
        return (right, 0);
    }
    let space = (KEPT - digit_count(left)).min(HALF_DIGITS);
    let lost = HALF_DIGITS - space;
    let (middle, rest) = divide_by_power(right, lost);
    let digits = left * POWERS[space as usize] + middle;
    if rest == 0 { (digits, lost as i32) } else { (digits * 10 + 1, lost as i32 - 1) }
}

/// Removes digits on the right, and rounds.
///
/// - `coefficient`: the digits.
/// - `count`: the number of digits to remove.
/// - `method`: the rounding method.
/// - `negative`: true if the number has a minus sign.
fn drop_digits(coefficient: u128, count: u32, method: Rounding, negative: bool) -> (u128, Loss) {
    let (kept, rest) = divide_by_power(coefficient, count);
    if rest == 0 {
        return (kept, Loss::Nothing);
    }
    // Change the digits into a binary fraction that is less than, equal to, or more than one
    // half. The fraction of a number with many digits is always small.
    let half = POWERS.get(count as usize).map_or(u128::MAX, |power| power / 2);
    let fraction = match rest.cmp(&half) {
        Ordering::Less => 1,
        Ordering::Equal => 1 << 127,
        Ordering::Greater => u128::MAX,
    };
    let is_odd = if method == Rounding::ForShorter { kept % 5 != 0 } else { kept & 1 != 0 };
    if method.increments(negative, is_odd, fraction) {
        (kept + 1, Loss::Incremented)
    } else {
        (kept, Loss::Truncated)
    }
}

/// Compares two numbers. Returns no result if one of them is a NaN.
///
/// - `first`, `second`: the numbers.
pub fn compare(first: Number, second: Number) -> Option<Ordering> {
    /// Compares two finite numbers that are not zero, and ignores the signs.
    fn compare_magnitudes(first: Number, second: Number) -> Ordering {
        first.high_exponent().cmp(&second.high_exponent()).then_with(|| {
            // The first digits have the same place. Thus write zeros on the right of the
            // number that has less digits.
            let moved = |number: Number, other: Number| {
                number.coefficient * POWERS[(number.exponent - other.exponent).max(0) as usize]
            };
            moved(first, second).cmp(&moved(second, first))
        })
    }

    if first.is_nan() || second.is_nan() {
        return None;
    }
    // Put the numbers into five groups: infinity, a number or zero, with the two signs.
    let group = |number: Number| match (number.is_finite(), number.negative) {
        _ if number.is_zero() => 0,
        (true, negative) => 1 - 2 * i32::from(negative),
        (false, negative) => 2 - 4 * i32::from(negative),
    };
    Some(group(first).cmp(&group(second)).then_with(|| match group(first) {
        1 => compare_magnitudes(first, second),
        -1 => compare_magnitudes(second, first),
        _ => Ordering::Equal,
    }))
}

/// How an instruction rounds its result.
#[derive(Clone, Copy, Debug)]
pub struct RoundingOptions {
    /// The rounding method.
    pub method: Rounding,
    /// True if a rounded result causes the inexact exception.
    pub reports_inexact: bool,
    /// True if a result that does not have the preferred exponent causes the quantum
    /// exception.
    pub reports_quantum: bool,
}

impl RoundingOptions {
    /// Signals the inexact exception or the quantum exception. Returns the program
    /// interruption that occurs after the CPU writes the result.
    ///
    /// - `control`: the floating-point-control register.
    /// - `loss`: the digits that the result does not contain.
    /// - `has_other_exponent`: true if the exponent of the result is not the preferred one.
    pub fn signal(
        self,
        control: &mut FloatControl,
        loss: Loss,
        has_other_exponent: bool,
    ) -> Result<(), Trap> {
        if loss != Loss::Nothing && self.reports_inexact {
            control
                .signal(FloatException::Inexact)
                .map_err(|_| Trap::data(loss.exception_code(0)))?;
        }
        if (loss != Loss::Nothing || has_other_exponent) && self.reports_quantum {
            control.signal(FloatException::Quantum)?;
        }
        Ok(())
    }
}

/// Selects the exact results that cause the quantum exception. A result that is not exact
/// always causes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuantumRule {
    /// The result does not have the preferred exponent.
    OtherExponent,
    /// The exponent of the result is larger than the preferred one.
    LargerExponent,
    /// The rule for a quotient: the exponent is at a limit of the format, and a different
    /// format can have a better exponent.
    Quotient,
}

/// The result of an operation, before the CPU rounds it.
#[derive(Clone, Copy, Debug)]
pub struct Exact {
    /// The number. It can have more digits than the result.
    pub number: Number,
    /// The preferred exponent.
    pub preferred: i32,
    /// The rule for the quantum exception of an exact result.
    pub rule: QuantumRule,
}

impl From<Number> for Exact {
    /// Makes a result that prefers the exponent that it has.
    ///
    /// - `number`: the number.
    fn from(number: Number) -> Self {
        Self::new(number, number.exponent)
    }
}

impl Exact {
    /// Makes a result.
    ///
    /// - `number`: the number.
    /// - `preferred`: the preferred exponent.
    pub const fn new(number: Number, preferred: i32) -> Self {
        Self { number, preferred, rule: QuantumRule::OtherExponent }
    }

    /// Makes the result short, and signals the exceptions. Returns a trap if the CPU must not
    /// write a result.
    ///
    /// - `S`: the size of the result.
    /// - `L`: the size of the result if an overflow or an underflow causes a program
    ///   interruption. The result has the number of digits of `S` also in this condition.
    /// - `control`: the floating-point-control register.
    /// - `options`: the masks of the instruction.
    /// - `scale`: the number that changes the exponent in this condition.
    pub fn round<S: DecimalFloat, L: DecimalFloat>(
        self,
        control: &mut FloatControl,
        options: RoundingOptions,
        scale: i32,
    ) -> Result<Rounded<Number>, Trap> {
        if self.number.is_finite() {
            return Ok(self.round_finite::<S, L>(control, options, scale));
        }
        Ok(Rounded { number: self.number.quiet(control)?, is_scaled: false, trap: None })
    }

    /// Does the work of [`round`](Self::round) for a finite number.
    fn round_finite<S: DecimalFloat, L: DecimalFloat>(
        self,
        control: &mut FloatControl,
        options: RoundingOptions,
        scale: i32,
    ) -> Rounded<Number> {
        use FloatException::{Overflow, Underflow};

        let digits = S::PRECISION as i32;
        let Self { mut number, mut preferred, .. } = self;
        let is_zero = number.coefficient == 0;
        let (mut minimum, mut maximum) = (S::MIN_EXPONENT, S::MAX_EXPONENT);
        if is_zero {
            number.exponent = preferred.clamp(minimum, maximum);
        }

        // The CPU finds an underflow before it rounds.
        let is_tiny = number.is_subnormal::<S>();
        let scales_up = is_tiny && control.traps(Underflow);
        if scales_up {
            number.exponent += scale;
            preferred += scale;
            (minimum, maximum) = (L::MIN_EXPONENT, L::MAX_EXPONENT);
        }
        let excess = (number.digit_count() - digits).max(minimum - number.exponent).max(0);
        let (mut number, mut loss) = number.with_exponent(number.exponent + excess, options.method);
        number.remove_carry(digits);

        let is_large = !is_zero && !scales_up && number.high_exponent() > maximum + digits - 1;
        let scales_down = is_large && control.traps(Overflow);
        if scales_down {
            number.exponent -= scale;
            preferred -= scale;
            (minimum, maximum) = (L::MIN_EXPONENT, L::MAX_EXPONENT);
        } else if is_large {
            control.set_flag(Overflow);
            let is_infinity = options.method.increments(number.negative, true, u128::MAX);
            (number, loss) = if is_infinity {
                (Number::of_kind(Kind::Infinity, number.negative), Loss::Incremented)
            } else {
                let largest = POWERS[digits as usize] - 1;
                (Number::finite(number.negative, largest, maximum), Loss::Truncated)
            };
        } else if is_tiny && !scales_up && loss != Loss::Nothing {
            control.set_flag(Underflow);
        }
        if loss == Loss::Nothing {
            number.with_nearest_exponent(preferred.clamp(minimum, maximum), S::PRECISION);
        }
        if scales_up || scales_down {
            let exception = if scales_up { Underflow } else { Overflow };
            let trap = Trap::data(loss.exception_code(exception as u8));
            return Rounded { number, is_scaled: true, trap: Some(trap) };
        }

        let has_other_exponent = match self.rule {
            QuantumRule::OtherExponent => number.exponent != preferred,
            QuantumRule::LargerExponent => number.exponent > preferred,
            QuantumRule::Quotient => {
                let can_be_larger = number.exponent == maximum && number.coefficient % 10 == 0;
                can_be_larger && number.exponent != preferred
                    || number.exponent == minimum && number.exponent > preferred
            }
        };
        let trap = options.signal(control, loss, has_other_exponent).err();
        Rounded { number, is_scaled: false, trap }
    }
}

/// An operation with two numbers.
pub trait Calculation: 'static {
    /// Calculates the result.
    ///
    /// - `S`: the size of the result.
    /// - `operands`: the two numbers.
    /// - `method`: the rounding method.
    fn exact<S: DecimalFloat>(operands: [Number; 2], method: Rounding) -> Exact;
}

/// Defines operations.
macro_rules! calculations {
    ($($(#[$doc:meta])* $name:ident<$size:ident>, |$first:ident, $second:ident, $method:ident| $result:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        pub struct $name;

        impl Calculation for $name {
            fn exact<$size: DecimalFloat>([$first, $second]: [Number; 2], $method: Rounding) -> Exact {
                $result
            }
        }
    )*};
}

calculations! {
    /// The sum of two numbers.
    Sum<S>, |first, second, method| first.plus::<S>(second, method);
    /// The difference of two numbers.
    Difference<S>, |first, second, method| first.plus::<S>(-second, method);
    /// The product of two numbers.
    Product<S>, |first, second, _method| first.times(second);
    /// The quotient of two numbers.
    Quotient<S>, |first, second, _method| first.divided_by::<S>(second);
}

/// The size of a decimal number.
pub trait DecimalFloat: FloatSize {
    /// The number of digits.
    const PRECISION: u32;
    /// The smallest exponent of the last digit.
    const MIN_EXPONENT: i32;
    /// The largest exponent of the last digit.
    const MAX_EXPONENT: i32;
    /// The number that changes the exponent, if an overflow or an underflow causes a program
    /// interruption.
    const SCALE: i32;
    /// The same number for an instruction that makes a number of this size shorter.
    const SHORTENING_SCALE: i32;

    /// Decodes the bits of a number.
    fn unpack(self) -> Number;

    /// Makes the bits of a number. The exponent and the coefficient must fit.
    ///
    /// - `number`: the number. A payload loses digits on the left if they do not fit.
    fn pack(number: Number) -> Self;
}

/// Decodes groups of ten bits.
///
/// - `bits`: the groups. The last group is in the low bits.
/// - `count`: the number of groups, 11 or less.
#[inline(always)]
fn value_of_groups(bits: u128, count: u32) -> u128 {
    // An integer of 64 bits has space for six groups.
    let part = |first: u32, last: u32| {
        (first..last).rev().fold(0, |value: u64, index| {
            value * 1000 + u64::from(GROUP_VALUES[(bits >> (10 * index)) as usize & 0x3FF])
        })
    };
    let right = u128::from(part(0, count.min(5)));
    if count <= 5 { right } else { u128::from(part(5, count)) * POWERS[15] + right }
}

/// Makes groups of ten bits.
///
/// - `value`: the number.
/// - `count`: the number of groups, 11 or less. The result does not contain the other digits.
#[inline(always)]
fn groups_of_value(value: u128, count: u32) -> u128 {
    let part = |mut value: u64, count: u32| {
        (0..count).fold(0, |groups: u128, index| {
            let group = GROUPS[(value % 1000) as usize];
            value /= 1000;
            groups | u128::from(group) << (10 * index)
        })
    };
    if count <= 5 {
        return part(value as u64, count);
    }
    let (left, right) = divide(value, POWERS[15]);
    part(right as u64, 5) | part(left as u64, count - 5) << 50
}

/// Implements [`DecimalFloat`]. `groups` is the number of groups of ten bits.
macro_rules! decimal_float {
    ($($type:ty, groups: $groups:expr, exponent: $minimum:expr, scale: $scale:expr;)*) => {$(
        impl DecimalFloat for $type {
            const PRECISION: u32 = 3 * $groups + 1;
            const MIN_EXPONENT: i32 = $minimum;
            // There are three values of the two high bits of the exponent.
            const MAX_EXPONENT: i32 =
                $minimum + (3 << (<$type>::BITS - 6 - 10 * $groups)) - 1;
            const SCALE: i32 = $scale;
            const SHORTENING_SCALE: i32 = $scale / 3;

            #[inline(always)]
            fn unpack(self) -> Number {
                /// The place of the five bits after the sign.
                const LEFT: u32 = <$type>::BITS - 6;
                let negative = self >> (LEFT + 5) != 0;
                let left = (self >> LEFT) as u32 & 31;
                // The bits of an extended number are its bits. This changes the type only.
                #[allow(clippy::unnecessary_cast)]
                let trailing = value_of_groups(self as u128, $groups);
                let (high, digit) = match left {
                    30.. => {
                        let kind = match (left, self >> (LEFT - 1) & 1) {
                            (30, _) => Kind::Infinity,
                            (_, 0) => Kind::QuietNan,
                            _ => Kind::SignalingNan,
                        };
                        return Number { coefficient: trailing, ..Number::of_kind(kind, negative) };
                    }
                    24.. => (left >> 1 & 3, 8 + (left & 1)),
                    _ => (left >> 3, left & 7),
                };
                let low = (self >> (10 * $groups)) as i32 & ((1 << (LEFT - 10 * $groups)) - 1);
                let exponent = (high as i32) << (LEFT - 10 * $groups) | low;
                let coefficient = u128::from(digit) * POWERS[3 * $groups] + trailing;
                Number::finite(negative, coefficient, exponent + $minimum)
            }

            #[inline(always)]
            fn pack(number: Number) -> Self {
                const LEFT: u32 = <$type>::BITS - 6;
                let sign = <$type>::from(number.negative) << (LEFT + 5);
                // The first digit is not in the groups. An infinity or a NaN does not have it.
                let (digit, rest) = divide(number.coefficient, POWERS[3 * $groups]);
                let trailing = groups_of_value(rest, $groups) as $type;
                // The signaling NaN has one more bit after the five bits.
                let special = match number.kind {
                    Kind::Finite => {
                        let digit = digit as $type;
                        let exponent = (number.exponent - $minimum) as $type;
                        let high = exponent >> (LEFT - 10 * $groups);
                        let left =
                            if digit < 8 { high << 3 | digit } else { 24 | high << 1 | digit & 1 };
                        let low = exponent & ((1 << (LEFT - 10 * $groups)) - 1);
                        return sign | left << LEFT | low << (10 * $groups) | trailing;
                    }
                    Kind::Infinity | Kind::ZeroDivide => 60,
                    Kind::QuietNan => 62,
                    Kind::SignalingNan => 63,
                };
                sign | special << (LEFT - 1) | trailing
            }
        }
    )*};
}

decimal_float! {
    u32, groups: 2, exponent: -101, scale: 0;
    u64, groups: 5, exponent: -398, scale: 576;
    u128, groups: 11, exponent: -6176, scale: 9216;
}
