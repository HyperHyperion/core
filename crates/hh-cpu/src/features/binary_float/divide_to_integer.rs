// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `DIEBR` and `DIDBR`: divide, with an integer as the quotient.

use std::cmp::Ordering;

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::binary::{BinaryFloat, Kind, Number};
use crate::float::{Rounding, read_checked};
use crate::format::RrfA;
use crate::program::{ProgramCode, Trap};

/// The quotient and the remainder. The remainder can have too many bits.
struct Division {
    /// The quotient. It is an integer that fits in a register, if its exponent fits.
    quotient: Number,
    /// The remainder.
    remainder: Number,
    /// True if the quotient has more bits than fit in a register. Then the program must divide
    /// the remainder again.
    is_partial: bool,
}

/// Makes the `rest` operand of [`Rounding::increments`], for a remainder that is not zero.
///
/// - `to_half`: the relation between the remainder and one half of the divisor.
const fn fraction(to_half: Ordering) -> u128 {
    match to_half {
        Ordering::Less => 1,
        Ordering::Equal => 1 << 127,
        Ordering::Greater => u128::MAX,
    }
}

/// Divides two finite numbers, if the exponent of the dividend is smaller than that of the
/// divisor. Thus the quotient is zero or one.
///
/// - `dividend`, `divisor`: the numbers.
/// - `rounding`: the rounding method for the quotient.
/// - `remainder_rounding`: the rounding method for the remainder.
fn divide_small(
    dividend: Number,
    divisor: Number,
    rounding: Rounding,
    remainder_rounding: Rounding,
) -> Division {
    let negative = dividend.negative != divisor.negative;
    let to_half = if dividend.exponent + 1 == divisor.exponent {
        dividend.significand.cmp(&divisor.significand)
    } else {
        Ordering::Less
    };
    let increments = rounding.increments(negative, false, fraction(to_half));
    let remainder = if increments {
        let subtrahend = Number { negative: !dividend.negative, ..divisor };
        dividend.plus(subtrahend, remainder_rounding)
    } else {
        dividend
    };
    let quotient = Number::integer(negative, increments.into());
    Division { quotient, remainder, is_partial: false }
}

/// Divides two finite numbers, if the exponent of the dividend is not smaller than that of
/// the divisor.
///
/// - `S`: the size of the numbers.
/// - `dividend`, `divisor`: the numbers.
/// - `rounding`: the rounding method for the quotient.
fn divide_large<S: BinaryFloat>(dividend: Number, divisor: Number, rounding: Rounding) -> Division {
    let negative = dividend.negative != divisor.negative;
    let precision = S::PRECISION as i32;
    let [high, low] = [dividend, divisor].map(|number| number.significand >> (128 - precision));

    // All bits of the quotient need this shift. But calculate only the bits that fit.
    let full_shift = dividend.exponent - divisor.exponent;
    let shift = full_shift.min(precision - i32::from(high >= low));
    let (mut integer, mut rest) = ((high << shift) / low, (high << shift) % low);
    let mut remainder_negative = dividend.negative;
    let is_partial = shift < full_shift && rest != 0;
    if !is_partial
        && rest != 0
        && rounding.increments(negative, integer & 1 != 0, fraction((2 * rest).cmp(&low)))
    {
        integer += 1;
        rest = low - rest;
        remainder_negative = !dividend.negative;
    }
    // If the remainder is zero, it has the sign of the dividend, because the quotient does not
    // increment.
    let unit = dividend.exponent - shift - (precision - 1);
    Division {
        quotient: Number::finite(negative, full_shift - shift + 127, integer),
        remainder: Number::finite(remainder_negative, unit + 127, rest),
        is_partial,
    }
}

/// `DIEBR`, `DIDBR`: divides, and makes an integer quotient and a remainder.
///
/// The condition code is 2 or 3 if the remainder is not the last remainder. It is 1 or 3 if
/// the exponent of the quotient is too large. Then the quotient has a smaller exponent.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` receives the remainder, and `r3` receives the quotient. `m4` is
///   the rounding method for the quotient.
pub fn divide_to_integer<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    let current = cpu.float_control.binary_rounding();
    let has_extension = cpu.instructions().has_facility(super::FLOAT_EXTENSION);
    let rounding = Rounding::of_binary(op.m4.number(), current, has_extension)?;
    if op.r1 == op.r2 || op.r2 == op.r3 || op.r1 == op.r3 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let first = read_checked::<A, S>(cpu, op.r1)?.unpack();
    let second = read_checked::<A, S>(cpu, op.r2)?.unpack();

    let division = match (first.kind, second.kind) {
        (Kind::Finite, Kind::Finite) if first.exponent < second.exponent => {
            divide_small(first, second, rounding, current)
        }
        (Kind::Finite, Kind::Finite) => divide_large::<S>(first, second, rounding),
        (Kind::Zero | Kind::Finite, Kind::Finite | Kind::Infinity) => Division {
            quotient: Number::of_kind(Kind::Zero, first.negative != second.negative),
            remainder: first,
            is_partial: false,
        },
        _ => {
            // One operand is a NaN, or the operation is not valid.
            let nan = Number::select_nan([first, second]).unwrap_or(Number::INVALID);
            cpu.write_exact::<S>(op.r1, nan)?;
            cpu.write_exact::<S>(op.r3, nan)?;
            cpu.psw.condition = 1;
            return Ok(());
        }
    };

    let mut quotient = division.quotient;
    let is_too_large = quotient.exponent > S::MAX_EXPONENT;
    if is_too_large {
        quotient.exponent -= S::ARITHMETIC_SCALE;
    }
    // A remainder that is not the last one is exact, and it causes no exception.
    let mut no_exceptions = Default::default();
    let control = if division.is_partial { &mut no_exceptions } else { &mut cpu.float_control };
    let remainder = division.remainder.round::<S>(control, current.into(), S::ARITHMETIC_SCALE)?;
    S::pack(remainder.number).write(cpu, op.r1);
    S::pack(quotient).write(cpu, op.r3);
    cpu.psw.condition = 2 * u8::from(division.is_partial) + u8::from(is_too_large);
    remainder.end()
}
