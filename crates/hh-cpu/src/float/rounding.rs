// SPDX-License-Identifier: QPL-1.0

//! Rounding methods.

use std::cmp::Ordering;

use super::FloatException;
use crate::program::{ProgramCode, Trap};

/// What the CPU does with a result that has too many digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// Ignore the digits that do not fit.
    TowardZero,
    /// Select the nearest number. If two are equally near, select the larger magnitude.
    NearestAway,
    /// Select the nearest number. If two are equally near, select the even number.
    NearestEven,
    /// Select the nearest number. If two are equally near, select the smaller magnitude.
    NearestZero,
    /// Select the next larger number.
    TowardPlus,
    /// Select the next smaller number.
    TowardMinus,
    /// Select the larger magnitude.
    AwayFromZero,
    /// Ignore the digits that do not fit, but make the last digit odd if they are not zero.
    /// Then the program can round the result again to a shorter number, without an error.
    /// In a decimal number, the CPU changes the last digit only if it is 0 or 5.
    ForShorter,
}

impl Rounding {
    /// Decodes the mask of an instruction that changes a hexadecimal number into an
    /// integer.
    ///
    /// - `mask`: the mask, 0 to 15.
    pub fn of_hexadecimal(mask: u8) -> Result<Self, Trap> {
        Ok(match mask {
            0 | 5 => Self::TowardZero,
            1 => Self::NearestAway,
            4 => Self::NearestEven,
            6 => Self::TowardPlus,
            7 => Self::TowardMinus,
            _ => return Err(ProgramCode::SPECIFICATION.into()),
        })
    }

    /// Decodes the mask of an instruction that rounds a binary number.
    ///
    /// - `mask`: the mask, 0 to 15.
    /// - `current`: the rounding method in the floating-point-control register.
    /// - `has_extension`: true if the CPU has the floating-point-extension facility.
    pub fn of_binary(mask: u8, current: Self, has_extension: bool) -> Result<Self, Trap> {
        Ok(match mask {
            0 => current,
            1 => Self::NearestAway,
            3 if has_extension => Self::ForShorter,
            4 => Self::NearestEven,
            5 => Self::TowardZero,
            6 => Self::TowardPlus,
            7 => Self::TowardMinus,
            _ => return Err(ProgramCode::SPECIFICATION.into()),
        })
    }

    /// Decodes the mask of an instruction that rounds a decimal number.
    ///
    /// - `mask`: the mask, 0 to 15. It selects a method if its high bit is one.
    /// - `current`: the rounding method in the floating-point-control register.
    pub const fn of_decimal(mask: u8, current: Self) -> Self {
        match mask {
            0 | 2 => current,
            1 => Self::NearestAway,
            3 => Self::ForShorter,
            // 4 to 7 are the same methods as 8 to 11.
            4..=7 => Self::of_decimal_mode(mask - 4),
            _ => Self::of_decimal_mode(mask & 7),
        }
    }

    /// Decodes a decimal rounding mode of the floating-point-control register.
    ///
    /// - `mode`: the mode, 0 to 7.
    pub const fn of_decimal_mode(mode: u8) -> Self {
        match mode {
            0 => Self::NearestEven,
            1 => Self::TowardZero,
            2 => Self::TowardPlus,
            3 => Self::TowardMinus,
            4 => Self::NearestAway,
            5 => Self::NearestZero,
            6 => Self::AwayFromZero,
            _ => Self::ForShorter,
        }
    }

    /// Returns true if the CPU must add one to the last digit that it keeps.
    ///
    /// - `negative`: true if the number is less than zero.
    /// - `is_odd`: true if the last digit that the CPU keeps is odd. For
    ///   [`ForShorter`](Self::ForShorter), true if the last digit already shows that there are
    ///   more digits.
    /// - `rest`: the digits that do not fit, as a fraction of one unit of the last digit.
    ///   The high bit is one half. A bit on the right can show that there are more digits.
    #[inline]
    pub fn increments(self, negative: bool, is_odd: bool, rest: u128) -> bool {
        let to_half = rest.cmp(&(1 << 127));
        match self {
            Self::TowardZero => false,
            Self::NearestAway => to_half != Ordering::Less,
            Self::NearestZero => to_half == Ordering::Greater,
            Self::AwayFromZero => rest != 0,
            Self::NearestEven => {
                to_half == Ordering::Greater || to_half == Ordering::Equal && is_odd
            }
            Self::TowardPlus => rest != 0 && !negative,
            Self::TowardMinus => rest != 0 && negative,
            Self::ForShorter => rest != 0 && !is_odd,
        }
    }
}

/// The digits that an operation did not keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loss {
    /// All of them are zero.
    Nothing,
    /// The magnitude of the result is too small.
    Truncated,
    /// The magnitude of the result is too large.
    Incremented,
}

impl Loss {
    /// Makes the data-exception code of a result.
    ///
    /// - `exception`: the exception that causes the program interruption, or zero.
    pub const fn exception_code(self, exception: u8) -> u8 {
        exception
            | match self {
                Self::Nothing => 0,
                Self::Truncated => FloatException::Inexact as u8,
                Self::Incremented => FloatException::Inexact as u8 | 4,
            }
    }
}

/// A result that the CPU made short.
///
/// - `N`: the type of the number.
#[derive(Clone, Copy, Debug)]
pub struct Rounded<N> {
    /// The number.
    pub number: N,
    /// True if the exponent is not correct, because there is an overflow or an underflow
    /// that causes a program interruption.
    pub is_scaled: bool,
    /// The program interruption that occurs after the CPU writes the result.
    pub trap: Option<Trap>,
}

impl<N> Rounded<N> {
    /// Ends the instruction. Use this function after the CPU writes the result.
    #[inline(always)]
    pub fn end(self) -> Result<(), Trap> {
        self.trap.map_or(Ok(()), Err)
    }
}
