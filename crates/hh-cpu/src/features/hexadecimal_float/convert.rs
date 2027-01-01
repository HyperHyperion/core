// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that change the size of a hexadecimal number, or convert integers.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::hexadecimal::{HexFloat, Number, Shorten, Significance, complete};
use crate::float::{FloatOperands, Rounding, read_checked};
use crate::format::{Rre, RrfC};
use crate::operand::{Operand, Word};
use crate::program::Trap;

/// `LDER`, `LDE`, `LXER`, `LXE`, `LXDR`, `LXD`: changes a number to a larger size.
///
/// - `S`: the size of the number.
/// - `L`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn lengthen<A: Arch, F: FloatOperands, S: HexFloat, L: HexFloat + From<S>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    L::require(cpu, op.first())?;
    let number: S = op.second(cpu)?;
    L::pack_clean(number.unpack().lengthen()).write(cpu, op.first());
    Ok(())
}

/// `LEDR`, `LDXR`, `LEXR`: changes a number to a smaller size, and rounds it.
///
/// - `L`: the size of the number.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn round<A: Arch, F: FloatOperands, L: Shorten<S>, S: HexFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    S::require(cpu, op.first())?;
    let number: L = op.second(cpu)?;
    let result = L::round(number.unpack());
    if result.fraction == S::default() {
        // The instruction does not normalize, and thus it keeps the characteristic.
        S::pack(result).write(cpu, op.first());
        return Ok(());
    }
    complete(cpu, op.first(), result, Significance::Ignore).1
}

/// `CEFR`, `CDFR`, `CXFR`, `CEGR`, `CDGR`, `CXGR`: converts an integer. The digits that do not
/// fit are lost.
///
/// - `I`: the type of the integer.
/// - `S`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is a general register.
pub fn from_integer<A: Arch, I: Operand + Into<i64>, S: HexFloat>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap>
where
    u128: Shorten<S>,
{
    S::require(cpu, op.r1)?;
    let value: i64 = cpu.register::<I>(op.r2).into();
    S::pack_clean(u128::shorten(Number::from(value))).write(cpu, op.r1);
    Ok(())
}

/// `CFER`, `CFDR`, `CFXR`, `CGER`, `CGDR`, `CGXR`: converts a number to an integer. If the
/// integer does not fit, the result is the nearest integer that fits, and the condition code
/// is 3.
///
/// - `S`: the size of the number.
/// - `W`: the size of the integer.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is a general register, and `m3` is the rounding method.
pub fn to_integer<A: Arch, S: HexFloat, W: Word>(cpu: &mut Cpu<A>, op: RrfC) -> Result<(), Trap>
where
    u128: From<S>,
{
    let rounding = Rounding::of_hexadecimal(op.m3.number())?;
    let number: Number<u128> = read_checked::<A, S>(cpu, op.r2)?.unpack().lengthen();
    let magnitude = number.to_integer(rounding);
    // The magnitude of the smallest integer is larger by one than that of the largest integer.
    let limit = (W::SIGN.to_bits() - u64::from(!number.negative)) as u128;
    cpu.psw.condition = if magnitude > limit { 3 } else { number.condition() };
    let magnitude = magnitude.min(limit) as u64;
    let result = if number.negative { magnitude.wrapping_neg() } else { magnitude };
    cpu.set_register(op.r1, W::from_bits(result));
    Ok(())
}
