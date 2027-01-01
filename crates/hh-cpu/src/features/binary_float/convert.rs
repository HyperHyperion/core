// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that change the size of a binary number, or convert integers.

use super::FLOAT_EXTENSION;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::binary::{BinaryFloat, Loss, Number, RoundingOptions};
use crate::float::{FloatException, FloatOperands, Rounding, read_checked};
use crate::format::RrfE;
use crate::operand::{Operand, Word};
use crate::program::{ProgramCode, Trap};

/// Decodes the masks of an instruction that rounds.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m3` is the rounding method. Bit 1 of `m4` is one to ignore the
///   inexact exception.
fn rounding_options<A: Arch>(cpu: &Cpu<A>, op: RrfE) -> Result<RoundingOptions, Trap> {
    let has_extension = cpu.instructions().has_facility(FLOAT_EXTENSION);
    let current = cpu.float_control.binary_rounding();
    Ok(RoundingOptions {
        method: Rounding::of_binary(op.m3.number(), current, has_extension)?,
        reports_inexact: !has_extension || op.m4.number() & 4 == 0,
    })
}

/// Decodes the masks of an instruction that did not have masks before the
/// floating-point-extension facility.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn added_rounding_options<A: Arch>(cpu: &Cpu<A>, op: RrfE) -> Result<RoundingOptions, Trap> {
    if op.m3.number() | op.m4.number() != 0 && !cpu.instructions().has_facility(FLOAT_EXTENSION) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    rounding_options(cpu, op)
}

/// Signals the inexact exception, if a result lost digits. Use this function after the CPU
/// wrote the result.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `options`: the masks of the instruction.
/// - `loss`: the digits that the result does not contain.
fn signal_loss<A: Arch>(
    cpu: &mut Cpu<A>,
    options: RoundingOptions,
    loss: Loss,
) -> Result<(), Trap> {
    if loss == Loss::Nothing || !options.reports_inexact {
        return Ok(());
    }
    cpu.float_control
        .signal(FloatException::Inexact)
        .map_err(|trap| Trap { data: loss.exception_code(0), ..trap })
}

/// `LDEBR`, `LDEB`, `LXEBR`, `LXEB`, `LXDBR`, `LXDB`: changes a number to a larger size.
///
/// - `S`: the size of the number.
/// - `L`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn lengthen<A: Arch, F: FloatOperands, S: BinaryFloat, L: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    L::require(cpu, op.first())?;
    let number: S = op.second(cpu)?;
    cpu.write_exact::<L>(op.first(), number.unpack())
}

/// `LEDBR`, `LDXBR`, `LEXBR`: changes a number to a smaller size, and rounds it.
///
/// If an overflow or an underflow causes a program interruption, the result has the size of
/// the operand.
///
/// - `L`: the size of the number.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn round<A: Arch, L: BinaryFloat, S: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    L::require(cpu, op.r1)?;
    let number = read_checked::<A, L>(cpu, op.r2)?.unpack();
    let options = added_rounding_options(cpu, op)?;
    let result = number.round::<S>(&mut cpu.float_control, options, L::SHORTENING_SCALE)?;
    if result.is_scaled {
        L::pack(result.number).write(cpu, op.r1);
    } else {
        S::pack(result.number).write(cpu, op.r1);
    }
    result.end()
}

/// `FIEBR`, `FIDBR`, `FIXBR`: removes the digits after the point.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn integer_part<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: RrfE) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    S::require(cpu, op.r1)?;
    let options = rounding_options(cpu, op)?;
    let number = read_checked::<A, S>(cpu, op.r2)?.unpack();
    let (integer, loss) = number.integer_part(options.method);
    cpu.write_exact::<S>(op.r1, integer)?;
    signal_loss(cpu, options, loss)
}

/// `CEFBR`, `CDFBR`, `CELFBR`, `CEGBR` and others: converts an integer.
///
/// - `I`: the type of the integer.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is a general register.
pub fn from_integer<A: Arch, I: Operand + Into<i128>, S: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    S::require(cpu, op.r1)?;
    let options = added_rounding_options(cpu, op)?;
    let value: i128 = cpu.register::<I>(op.r2).into();
    let number = Number::integer(value < 0, value.unsigned_abs());
    let result = number.round::<S>(&mut cpu.float_control, options, 0)?;
    S::pack(result.number).write(cpu, op.r1);
    result.end()
}

/// `CFEBR`, `CFDBR`, `CLFEBR`, `CGEBR` and others: converts a number to an integer.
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
pub fn to_integer<A: Arch, S: BinaryFloat, W: Word, const SIGNED: bool>(
    cpu: &mut Cpu<A>,
    op: RrfE,
) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    let options = rounding_options(cpu, op)?;
    let number = read_checked::<A, S>(cpu, op.r2)?.unpack();
    let (integer, mut loss) = number.integer_part(options.method);

    let is_negative = number.negative || number.is_nan();
    let sign = u128::from(W::SIGN.to_bits());
    let limit = match (SIGNED, is_negative) {
        (true, true) => sign,
        (true, false) => sign - 1,
        (false, true) => 0,
        (false, false) => 2 * sign - 1,
    };
    let mut condition = number.condition();
    let mut magnitude = integer.magnitude();
    if magnitude > limit {
        cpu.float_control.signal(FloatException::Invalid)?;
        (magnitude, condition, loss) = (limit, 3, Loss::Truncated);
    }
    let bits = magnitude as u64;
    cpu.set_register(op.r1, W::from_bits(if is_negative { bits.wrapping_neg() } else { bits }));
    cpu.psw.condition = condition;
    signal_loss(cpu, options, loss)
}
