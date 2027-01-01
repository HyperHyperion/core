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

//! Relative branches and halfword immediate operands.

use super::handlers::{
    advance_index, count_down, is_selected, multiply_single, save_return_address,
};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Ri, Rre, Rsi, Rx};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, One, Two};
use crate::operand::Word;
use crate::operation::{add, calculate, compare, load, replace, test};
use crate::program::Trap;

/// Relative branches and halfword immediate operands.
#[derive(Clone, Copy, Debug)]
pub struct RelativeImmediate;

impl<A: Arch> Feature<A> for RelativeImmediate {
    fn name(&self) -> &'static str {
        "relative-immediate"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Nibble(0xA7, 0x0), "TMLH", test_register_under_mask::<A, 16>);
        set.add(Nibble(0xA7, 0x1), "TMLL", test_register_under_mask::<A, 0>);
        set.add(Nibble(0xA7, 0x4), "BRC", branch_relative_on_condition);
        set.add(Nibble(0xA7, 0x5), "BRAS", branch_relative_and_save);
        set.add(Nibble(0xA7, 0x6), "BRCT", branch_relative_on_count::<A, u32>);
        set.add(Nibble(0xA7, 0x8), "LHI", load::<A, Ri, u32, i16>());
        set.add(Nibble(0xA7, 0xA), "AHI", calculate::<A, Ri, u32, i16>(add));
        set.add(Nibble(0xA7, 0xC), "MHI", replace::<A, Ri, u32, i16>(multiply_single));
        set.add(Nibble(0xA7, 0xE), "CHI", test::<A, Ri, u32, i16>(compare));
        set.add(One(0x84), "BRXH", branch_relative_on_index::<A, u32, true>);
        set.add(One(0x85), "BRXLE", branch_relative_on_index::<A, u32, false>);
        set.add(One(0x71), "MS", replace::<A, Rx<false>, u32, u32>(multiply_single));
        set.add(Two(0xB252), "MSR", replace::<A, Rre, u32, u32>(multiply_single));
    }
}

/// `TMLL`, `TMLH` and others: examines the register bits that the mask selects.
///
/// - `SHIFT`: the number of register bits to the right of the halfword.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `i2` is the mask.
pub fn test_register_under_mask<A: Arch, const SHIFT: u32>(
    cpu: &mut Cpu<A>,
    op: Ri,
) -> Result<(), Trap> {
    let mask = op.i2 as u16;
    let selected = (cpu.register::<u64>(op.r1) >> SHIFT) as u16 & mask;
    cpu.psw.condition = match selected {
        0 => 0,
        all if all == mask => 3,
        // Some bits are one. The condition code shows the left selected bit.
        _ if selected.leading_zeros() == mask.leading_zeros() => 2,
        _ => 1,
    };
    Ok(())
}

/// `BRC`: branches if the mask selects the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the mask.
fn branch_relative_on_condition<A: Arch>(cpu: &mut Cpu<A>, op: Ri) -> Result<(), Trap> {
    if is_selected(cpu, op.r1) {
        cpu.branch_relative(op.i2.into());
    }
    Ok(())
}

/// `BRAS`: saves the return address and branches.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_relative_and_save<A: Arch>(cpu: &mut Cpu<A>, op: Ri) -> Result<(), Trap> {
    save_return_address(cpu, op.r1);
    cpu.branch_relative(op.i2.into());
    Ok(())
}

/// `BRCT`, `BRCTG`: subtracts one from a register, and branches if the result is
/// not zero.
///
/// - `W`: the part of the register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn branch_relative_on_count<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Ri) -> Result<(), Trap> {
    if count_down::<A, W>(cpu, op.r1) {
        cpu.branch_relative(op.i2.into());
    }
    Ok(())
}

/// `BRXH`, `BRXLE`, `BRXHG`, `BRXLG`: adds an increment to an index, and branches
/// on the result of a comparison with a limit.
///
/// - `W`: the part of each register that the instruction uses.
/// - `HIGH`: true to branch if the index is high. Otherwise, the instruction
///   branches if the index is low or equal.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn branch_relative_on_index<A: Arch, W: Word, const HIGH: bool>(
    cpu: &mut Cpu<A>,
    op: Rsi,
) -> Result<(), Trap> {
    if advance_index::<A, W>(cpu, op.r1, op.r3) == HIGH {
        cpu.branch_relative(op.i2.into());
    }
    Ok(())
}
