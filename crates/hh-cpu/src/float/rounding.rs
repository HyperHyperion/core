// SPDX-License-Identifier: QPL-1.0

//! Rounding methods.

use std::cmp::Ordering;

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
    /// Select the next larger number.
    TowardPlus,
    /// Select the next smaller number.
    TowardMinus,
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

    /// Returns true if the CPU must add one to the last digit that it keeps.
    ///
    /// - `negative`: true if the number is less than zero.
    /// - `is_odd`: true if the last digit that the CPU keeps is odd.
    /// - `rest`: the digits that do not fit, as a fraction of one unit of the last digit.
    ///   The high bit is one half. A bit on the right can show that there are more digits.
    #[inline]
    pub fn increments(self, negative: bool, is_odd: bool, rest: u128) -> bool {
        let to_half = rest.cmp(&(1 << 127));
        match self {
            Self::TowardZero => false,
            Self::NearestAway => to_half != Ordering::Less,
            Self::NearestEven => {
                to_half == Ordering::Greater || to_half == Ordering::Equal && is_odd
            }
            Self::TowardPlus => rest != 0 && !negative,
            Self::TowardMinus => rest != 0 && negative,
        }
    }
}
