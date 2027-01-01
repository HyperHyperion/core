// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that calculate with hexadecimal numbers.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::hexadecimal::{HexFloat, Number, Significance, complete};
use crate::float::{FloatOperands, ThreeFloatOperands, read_checked};
use crate::format::{Rr, Rre};
use crate::instruction_set::Handler;
use crate::program::Trap;

/// Reads the two numbers of an instruction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
pub(super) fn operands<A: Arch, F: FloatOperands, S: HexFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(Number<S>, Number<S>), Trap> {
    let first: S = read_checked(cpu, op.first())?;
    let second: S = op.second(cpu)?;
    Ok((first.unpack(), second.unpack()))
}

/// Adds the first operand and a number, and sets the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `prepare`: changes the second operand before the addition.
#[inline(always)]
fn add_changed<A: Arch, F: FloatOperands, S: HexFloat, const NORMALIZE: bool>(
    cpu: &mut Cpu<A>,
    op: F,
    prepare: impl Fn(Number<S>) -> Number<S>,
) -> Result<(), Trap> {
    let (first, second) = operands(cpu, op)?;
    let sum = first.plus::<NORMALIZE>(prepare(second));
    let (condition, result) = complete(cpu, op.first(), sum, Significance::Examine);
    cpu.psw.condition = condition;
    result
}

/// `AER`, `AE`, `AUR` and others: adds.
///
/// - `S`: the size of the numbers.
/// - `NORMALIZE`: true if the instruction normalizes the sum.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn add<A: Arch, F: FloatOperands, S: HexFloat, const NORMALIZE: bool>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    add_changed::<A, F, S, NORMALIZE>(cpu, op, |second| second)
}

/// `SER`, `SE`, `SUR` and others: subtracts.
///
/// - `S`: the size of the numbers.
/// - `NORMALIZE`: true if the instruction normalizes the difference.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn subtract<A: Arch, F: FloatOperands, S: HexFloat, const NORMALIZE: bool>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    add_changed::<A, F, S, NORMALIZE>(cpu, op, |second| -second)
}

/// `CER`, `CE`, `CDR` and others: compares.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare<A: Arch, F: FloatOperands, S: HexFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let (first, second) = operands::<A, F, S>(cpu, op)?;
    cpu.psw.condition = first.compare(second);
    Ok(())
}

/// `MEER`, `MDER`, `MDR`, `MXDR` and others: multiplies.
///
/// - `S`: the size of the two factors.
/// - `L`: the size of the product. It is not smaller than `S`.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply<A: Arch, F: FloatOperands, S: HexFloat, L: HexFloat + From<S>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    L::require(cpu, op.first())?;
    let (first, second) = operands::<A, F, S>(cpu, op)?;
    let product = first.lengthen::<L>().multiply(second.lengthen());
    complete(cpu, op.first(), product, Significance::Ignore).1
}

/// `DER`, `DE`, `DDR`, `DD`, `DXR`: divides.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn divide<A: Arch, F: FloatOperands, S: HexFloat>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    let (first, second) = operands::<A, F, S>(cpu, op)?;
    let quotient = first.divide(second)?;
    complete(cpu, op.first(), quotient, Significance::Ignore).1
}

/// `HER`, `HDR`: divides by two.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn halve<A: Arch, S: HexFloat>(cpu: &mut Cpu<A>, op: Rr) -> Result<(), Trap> {
    let (_, number) = operands::<A, Rr, S>(cpu, op)?;
    complete(cpu, op.r1, number.halve(), Significance::Ignore).1
}

/// `SQER`, `SQE`, `SQDR`, `SQD`, `SQXR`: calculates the square root.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn square_root<A: Arch, F: FloatOperands, S: HexFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let (_, number) = operands::<A, F, S>(cpu, op)?;
    let root = number.square_root()?;
    complete(cpu, op.first(), root, Significance::Ignore).1
}

/// `FIER`, `FIDR`, `FIXR`: removes the digits after the point.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn integer_part<A: Arch, S: HexFloat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let (_, number) = operands::<A, Rre, S>(cpu, op)?;
    S::pack_clean(number.integer_part()).write(cpu, op.r1);
    Ok(())
}

/// Makes a handler for `LPER`, `LNER`, `LTER`, `LCER` and others. It copies a number,
/// selects the sign, and sets the condition code.
///
/// - `S`: the size of the number.
/// - `sign`: calculates the new sign from the sign. True is a minus sign.
pub fn change_sign<A: Arch, F: FloatOperands, S: HexFloat>(
    sign: impl Fn(bool) -> bool + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let (_, number) = operands::<A, F, S>(cpu, op)?;
        let result = Number { negative: sign(number.negative), ..number };
        S::pack_clean(result).write(cpu, op.first());
        cpu.psw.condition = result.condition();
        Ok(())
    }
}

/// `MAER`, `MAE`, `MSER`, `MADR` and others: multiplies the second and the third operand, and
/// then adds or subtracts the first operand.
///
/// - `S`: the size of the numbers.
/// - `SUBTRACT`: true to subtract.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_and_add<A: Arch, F: ThreeFloatOperands, S: HexFloat, const SUBTRACT: bool>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let third: S = read_checked(cpu, op.third())?;
    let (first, second) = operands::<A, F, S>(cpu, op)?;
    let product = second.multiply(third.unpack());
    let sum = product.plus::<true>(if SUBTRACT { -first } else { first });
    complete(cpu, op.first(), sum, Significance::Ignore).1
}
