// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Translation of long operands.
//!
//! This version does not contain the Unicode instructions of the feature. Each of

//! Handlers for long operands that the program moves or compares with condition
//! code 3.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Rs;
use crate::long_operand::{LengthSize, LongOperand, compare_long, move_long};
use crate::operation::compare_logical;
use crate::program::Trap;

/// Reads the two operands and the padding character. A length that is not a multiple
/// of the character size causes a specification exception.
///
/// - `SIZE`: the number of bytes in a character.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the registers, and an address whose low bits are the padding character.
fn operands<A: Arch, const LONG: bool, const SIZE: usize>(
    cpu: &Cpu<A>,
    op: Rs<LONG>,
) -> Result<(LongOperand, LongOperand, [u8; SIZE]), Trap> {
    let first = LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    let second = LongOperand::read(cpu, op.r3, LengthSize::AddressMode)?;
    cpu.require_alignment(first.length | second.length, SIZE as u64)?;
    let address = cpu.address(op.a2).to_be_bytes();
    Ok((first, second, std::array::from_fn(|index| address[8 - SIZE + index])))
}

/// `MVCLE`, `MVCLU`: moves characters, and then fills the remaining part of the first
/// operand with the padding character. Condition code 3 tells the program to
/// continue.
///
/// - `SIZE`: the number of bytes in a character.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r3` are each the first of a pair.
pub fn move_long_extended<A: Arch, const LONG: bool, const SIZE: usize>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let (mut target, mut source, pad) = operands::<A, LONG, SIZE>(cpu, op)?;
    let condition = compare_logical(target.length, source.length);
    let done = move_long(cpu, &mut target, &mut source, pad)?;
    cpu.psw.condition = if done { condition } else { 3 };
    Ok(())
}

/// `CLCLE`, `CLCLU`: compares characters. The padding character follows the shorter
/// operand. Condition code 3 tells the program to continue.
///
/// - `SIZE`: the number of bytes in a character.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r3` are each the first of a pair.
pub fn compare_long_extended<A: Arch, const LONG: bool, const SIZE: usize>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let (mut first, mut second, pad) = operands::<A, LONG, SIZE>(cpu, op)?;
    let condition = compare_long(cpu, &mut first, &mut second, pad)?;
    cpu.psw.condition = condition.unwrap_or(3);
    Ok(())
}
