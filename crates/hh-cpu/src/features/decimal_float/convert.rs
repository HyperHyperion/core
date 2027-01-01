// SPDX-License-Identifier: QPL-1.0
// DFP.C        (C) Copyright Roger Bowler, 2007-2012
//              (C) and others 2024
// Translated to Rust from dfp.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that change the size of a decimal number, or convert integers.

use super::rounding_options;
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::float::decimal::{DecimalFloat, Exact, Kind, Number};
use crate::float::{FloatException, read_checked};
use crate::format::RrfE;
use crate::operand::{Operand, Word};
use crate::program::Trap;

/// Changes an infinity or a NaN to a different size.
///
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. If bit 0 of `m4` is one, a signaling NaN does not cause an
///   exception, and an infinity keeps its digits.
/// - `number`: the infinity or the NaN.
fn resize_special<S: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: RrfE,
    number: Number,
) -> Result<(), Trap> {
    let keeps = op.m4.number() & 8 != 0;
    let result = if keeps { number } else { number.quiet(&mut cpu.float_control)? };
    S::pack(result).write(cpu, op.r1);
    Ok(())
}

/// `LDETR`, `LXDTR`: changes a number to a larger size.
///
/// - `S`: the size of the number.
/// - `L`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The instruction does not use `m3`.
pub fn lengthen<S: DecimalFloat, L: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    L::require(cpu, op.r1)?;
    let number = read_checked::<_, S>(cpu, op.r2)?.unpack();
    if !number.is_finite() {
        return resize_special::<L>(cpu, op, number);
    }
    L::pack(number).write(cpu, op.r1);
    Ok(())
}

/// `LEDTR`, `LDXTR`: changes a number to a smaller size, and rounds it.
///
/// If an overflow or an underflow causes a program interruption, the result has the size of
/// the operand.
///
/// - `L`: the size of the number.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn round<L: DecimalFloat, S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfE) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    L::require(cpu, op.r1)?;
    let number = read_checked::<_, L>(cpu, op.r2)?.unpack();
    if !number.is_finite() {
        return resize_special::<S>(cpu, op, number);
    }
    let options = rounding_options(cpu, op.m3, op.m4);
    let control = &mut cpu.float_control;
    let result = Exact::from(number).round::<S, L>(control, options, L::SHORTENING_SCALE)?;
    if result.is_scaled {
        L::pack(result.number).write(cpu, op.r1);
    } else {
        S::pack(result.number).write(cpu, op.r1);
    }
    result.end()
}

/// `FIDTR`, `FIXTR`: removes the digits after the decimal point.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn integer_part<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfE) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let number = read_checked::<_, S>(cpu, op.r2)?.unpack();
    if !number.is_finite() {
        let result = number.quiet(&mut cpu.float_control)?;
        S::pack(result).write(cpu, op.r1);
        return Ok(());
    }
    let options = rounding_options(cpu, op.m3, op.m4);
    let (integer, loss) = number.integer_part(options.method);
    S::pack(integer).write(cpu, op.r1);
    options.signal(&mut cpu.float_control, loss, integer.exponent != number.exponent)
}

/// `CDGTR`, `CXGTR`, `CDFTR`, `CDLGTR` and others: converts an integer.
///
/// - `I`: the type of the integer.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is a general register.
pub fn from_integer<I: Operand + Into<i128>, S: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let value: i128 = cpu.register::<I>(op.r2).into();
    let number = Number::finite(value < 0, value.unsigned_abs(), 0);
    let options = rounding_options(cpu, op.m3, op.m4);
    let result = Exact::from(number).round::<S, S>(&mut cpu.float_control, options, 0)?;
    S::pack(result.number).write(cpu, op.r1);
    result.end()
}

/// `CGDTR`, `CGXTR`, `CFDTR`, `CLGDTR` and others: converts a number to an integer.
///
/// If the integer does not fit, the result is the nearest integer that fits. If the operand is
/// not a number, the result is the smallest integer. In these conditions, there is an invalid
/// exception, and the condition code is 3.
///
/// - `S`: the size of the number.
/// - `W`: the size of the integer.
/// - `SIGNED`: true if the integer has a sign.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is a general register.
pub fn to_integer<S: DecimalFloat, W: Word, const SIGNED: bool>(
    cpu: &mut Cpu<ZArch>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    let number = read_checked::<_, S>(cpu, op.r2)?.unpack();
    let is_negative = number.negative || number.is_nan();
    let sign = u128::from(W::SIGN.to_bits());
    let limit = match (SIGNED, is_negative) {
        (true, true) => sign,
        (true, false) => sign - 1,
        (false, true) => 0,
        (false, false) => 2 * sign - 1,
    };
    let options = rounding_options(cpu, op.m3, op.m4);
    let (integer, loss) = if number.kind == Kind::Finite {
        let (integer, loss) = number.integer_part(options.method);
        (integer.magnitude(), Some(loss))
    } else {
        (u128::MAX, None)
    };
    let result = loss.filter(|_| integer <= limit);
    if result.is_none() {
        cpu.float_control.signal(FloatException::Invalid)?;
    }
    let bits = integer.min(limit) as u64;
    cpu.set_register(op.r1, W::from_bits(if is_negative { bits.wrapping_neg() } else { bits }));
    let Some(loss) = result else {
        cpu.psw.condition = 3;
        return Ok(());
    };
    cpu.psw.condition = number.condition();
    options.signal(&mut cpu.float_control, loss, false)
}
