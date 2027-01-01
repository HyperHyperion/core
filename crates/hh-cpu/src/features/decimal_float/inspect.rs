// SPDX-License-Identifier: QPL-1.0
// DFP.C        (C) Copyright Roger Bowler, 2007-2012
//              (C) and others 2024
// Translated to Rust from dfp.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that compare decimal numbers, and handlers that read or change a part of a
//! number. Most of them do not cause IEEE exceptions.

use std::cmp::Ordering;

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::float::decimal::{self, DecimalFloat, Kind, Number};
use crate::float::{FloatException, read_checked};
use crate::format::{Rre, RrfA, Rx, Rxf};
use crate::program::Trap;

/// Reads the two operands of a comparison.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn operands<S: DecimalFloat>(cpu: &Cpu<ZArch>, op: Rre) -> Result<[Number; 2], Trap> {
    cpu.require_decimal_float()?;
    Ok([read_checked::<_, S>(cpu, op.r1)?.unpack(), read_checked::<_, S>(cpu, op.r2)?.unpack()])
}

/// Changes the result of a comparison into a condition code.
///
/// - `ordering`: the result.
const fn condition(ordering: Ordering) -> u8 {
    match ordering {
        Ordering::Equal => 0,
        Ordering::Less => 1,
        Ordering::Greater => 2,
    }
}

/// `CDTR`, `CXTR`, `KDTR`, `KXTR`: compares two numbers.
///
/// - `S`: the size of the numbers.
/// - `SIGNAL`: true if also a quiet NaN causes an exception.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare<S: DecimalFloat, const SIGNAL: bool>(
    cpu: &mut Cpu<ZArch>,
    op: Rre,
) -> Result<(), Trap> {
    let [first, second] = operands::<S>(cpu, op)?;
    let result = decimal::compare(first, second);
    let has_signal = [first, second].iter().any(|number| number.kind == Kind::SignalingNan);
    if result.is_none() && (SIGNAL || has_signal) {
        cpu.float_control.signal(FloatException::Invalid)?;
    }
    cpu.psw.condition = result.map_or(3, condition);
    Ok(())
}

/// `CEDTR`, `CEXTR`: compares the exponents of two numbers.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_exponents<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    let [first, second] = operands::<S>(cpu, op)?;
    let is_same_kind = first.kind == second.kind || first.is_nan() && second.is_nan();
    // An infinity and a NaN have the exponent zero in a `Number`.
    let result = is_same_kind.then(|| first.exponent.cmp(&second.exponent));
    cpu.psw.condition = result.map_or(3, condition);
    Ok(())
}

/// `LTDTR`, `LTXTR`: copies a number, and sets the condition code.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_and_test<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    let [_, number] = operands::<S>(cpu, op)?;
    let result = number.quiet(&mut cpu.float_control)?;
    S::pack(result).write(cpu, op.r1);
    cpu.psw.condition = result.condition();
    Ok(())
}

/// Writes a part of a number, or the number that identifies an infinity or a NaN.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is a general register.
/// - `part`: returns the part of a finite number.
fn extract<S: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: Rre,
    part: impl Fn(Number) -> i32,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    let number = read_checked::<_, S>(cpu, op.r2)?.unpack();
    let result = match number.kind {
        Kind::Finite => part(number),
        Kind::Infinity | Kind::ZeroDivide => -1,
        Kind::QuietNan => -2,
        Kind::SignalingNan => -3,
    };
    cpu.set_register(op.r1, i64::from(result) as u64);
    Ok(())
}

/// `EEDTR`, `EEXTR`: puts the exponent field of a number into a general register.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn extract_exponent<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    extract::<S>(cpu, op, |number| number.exponent - S::MIN_EXPONENT)
}

/// `ESDTR`, `ESXTR`: puts the number of digits into a general register. The zeros on the left
/// are not digits of the number.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn extract_significance<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    extract::<S>(cpu, op, Number::digit_count)
}

/// `IEDTR`, `IEXTR`: replaces the exponent field of a number. Some values make an infinity
/// or a NaN.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the general register with the exponent, and `r3` is the
///   number.
pub fn insert_exponent<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let mut number = read_checked::<_, S>(cpu, op.r3)?.unpack();
    (number.kind, number.exponent) = match cpu.register::<i64>(op.r2) {
        -1 => (Kind::Infinity, 0),
        -3 => (Kind::SignalingNan, 0),
        exponent if (0..=i64::from(S::MAX_EXPONENT - S::MIN_EXPONENT)).contains(&exponent) => {
            (Kind::Finite, exponent as i32 + S::MIN_EXPONENT)
        }
        _ => (Kind::QuietNan, 0),
    };
    S::pack(number).write(cpu, op.r1);
    Ok(())
}

/// `SLDT`, `SLXT`, `SRDT`, `SRXT`: moves the digits of a number. The exponent does not
/// change.
///
/// - `S`: the size of the number.
/// - `LEFT`: true to move the digits to the left.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low six bits of the address are the number of places.
pub fn shift<S: DecimalFloat, const LEFT: bool>(cpu: &mut Cpu<ZArch>, op: Rxf) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let number = read_checked::<_, S>(cpu, op.r3)?.unpack();
    let count = cpu.address(op.a2) as u32 & 0x3F;
    S::pack(number.shifted::<S, LEFT>(count)).write(cpu, op.r1);
    Ok(())
}

/// Sets the condition code to the value of one bit of a mask.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The address is the mask.
/// - `class`: returns the class of the number. Each class has one bit for the plus sign, and
///   then one bit for the minus sign.
fn test<S: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: Rx,
    class: impl Fn(Number) -> u32,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    let number = read_checked::<_, S>(cpu, op.r1)?.unpack();
    let bit = 0x800 >> (2 * class(number) + u32::from(number.negative));
    cpu.psw.condition = u8::from(cpu.address(op.a2) & bit != 0);
    Ok(())
}

/// `TDCET`, `TDCDT`, `TDCXT`: examines the class of a number.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn test_class<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rx) -> Result<(), Trap> {
    test::<S>(cpu, op, |number| match number.kind {
        Kind::Finite if number.is_zero() => 0,
        Kind::Finite if number.is_subnormal::<S>() => 1,
        Kind::Finite => 2,
        Kind::Infinity | Kind::ZeroDivide => 3,
        Kind::QuietNan => 4,
        Kind::SignalingNan => 5,
    })
}

/// `TDGET`, `TDGDT`, `TDGXT`: examines if a number is near the limits of its size.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn test_group<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rx) -> Result<(), Trap> {
    test::<S>(cpu, op, |number| {
        if !number.is_finite() {
            return 5;
        }
        let is_extreme = [S::MIN_EXPONENT, S::MAX_EXPONENT].contains(&number.exponent);
        let has_all_digits = number.digit_count() == S::PRECISION as i32;
        match (number.is_zero(), is_extreme, has_all_digits) {
            (true, false, _) => 0,
            (true, true, _) => 1,
            (false, true, _) => 2,
            (false, false, false) => 3,
            (false, false, true) => 4,
        }
    })
}
