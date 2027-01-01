// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT \& CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Long moves and comparisons with a length of more than 24 bits.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rs;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;
use crate::long_operand::{LengthSize, LongOperand, compare_long, move_long};
use crate::operation::compare_logical;
use crate::program::Trap;

/// Long moves and comparisons with a length of more than 24 bits.
#[derive(Clone, Copy, Debug)]
pub struct CompareMoveExtended;

impl<A: Arch> Feature<A> for CompareMoveExtended {
    fn name(&self) -> &'static str {
        "compare-move-extended"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xA8), "MVCLE", move_long_extended);
        set.add(One(0xA9), "CLCLE", compare_long_extended);
    }
}

/// Reads the two operands and the padding byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the registers, and an address whose low byte is the padding byte.
fn operands<A: Arch>(cpu: &Cpu<A>, op: Rs) -> Result<(LongOperand, LongOperand, u8), Trap> {
    Ok((
        LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?,
        LongOperand::read(cpu, op.r3, LengthSize::AddressMode)?,
        cpu.address(op.a2) as u8,
    ))
}

/// `MVCLE`: moves bytes, and then fills the remaining part of the first operand
/// with the padding byte. Condition code 3 tells the program to continue.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r3` are each the first of a pair.
fn move_long_extended<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    let (mut target, mut source, pad) = operands(cpu, op)?;
    let condition = compare_logical(target.length, source.length);
    let done = move_long(cpu, &mut target, &mut source, pad)?;
    cpu.psw.condition = if done { condition } else { 3 };
    Ok(())
}

/// `CLCLE`: compares bytes. The padding byte follows the shorter operand.
/// Condition code 3 tells the program to continue.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r3` are each the first of a pair.
fn compare_long_extended<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    let (mut first, mut second, pad) = operands(cpu, op)?;
    let condition = compare_long(cpu, &mut first, &mut second, pad)?;
    cpu.psw.condition = condition.unwrap_or(3);
    Ok(())
}
