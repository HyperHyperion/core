// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Translated to Rust from general3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that do something only if a mask selects a condition.

use super::{is_selected, selects};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Branch, Masked, RrfA, Rsy, Rxy};
use crate::instruction_set::Handler;
use crate::operand::{Extend, Word};
use crate::program::Trap;

/// Makes a handler that compares two operands, and branches if the mask selects the
/// result: `CRJ`, `CLGIB` and others. It does not change the condition code.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
/// - `comparison`: returns a condition code for the two operands.
pub fn compare_and_branch<A: Arch, F: Branch, W: Word, M: Extend<W>>(
    comparison: impl Fn(W, W) -> u8 + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let second = op.second::<A, M>(cpu)?.extend();
        if selects(op.mask(), comparison(cpu.register(op.first()), second)) {
            cpu.branch(op.branch_target(cpu));
        }
        Ok(())
    }
}

/// Makes a handler that compares two operands, and causes a data exception if the
/// mask selects the result: `CRT`, `CLGIT` and others.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
/// - `comparison`: returns a condition code for the two operands.
pub fn compare_and_trap<A: Arch, F: Masked, W: Word, M: Extend<W>>(
    comparison: impl Fn(W, W) -> u8 + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let second = op.second::<A, M>(cpu)?.extend();
        if selects(op.mask(), comparison(cpu.register(op.first()), second)) {
            return Err(Trap::COMPARE_AND_TRAP);
        }
        Ok(())
    }
}

/// Makes a handler that loads the second operand, and causes a data exception if the
/// result is zero: `LAT`, `LLGTAT` and others.
///
/// - `W`: the part of the register that the instruction changes.
/// - `M`: the type of the second operand.
/// - `convert`: calculates the result from the second operand.
pub fn load_and_trap<A: Arch, W: Word, M: Extend<W>>(
    convert: impl Fn(W) -> W + Copy + 'static,
) -> impl Handler<A, Rxy> {
    move |cpu: &mut Cpu<A>, op: Rxy| {
        let value = convert(cpu.fetch::<M>(cpu.address(op.a2))?.extend());
        cpu.set_register(op.r1, value);
        if value == W::default() { Err(Trap::COMPARE_AND_TRAP) } else { Ok(()) }
    }
}

/// `LOC`, `LOCR`, `LOCHI` and others: loads the second operand if the mask selects the
/// condition code. Otherwise, the instruction does not access the operand.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction changes.
/// - `M`: the type of the second operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_on_condition<A: Arch, F: Masked, W: Word, M: Extend<W>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    if is_selected(cpu, op.mask()) {
        let value = op.second::<A, M>(cpu)?.extend();
        cpu.set_register(op.target(), value);
    }
    Ok(())
}

/// `STOC`, `STOCG`, `STOCFH`: stores a register if the mask selects the condition
/// code.
///
/// - `W`: the part of the register that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
pub fn store_on_condition<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Rsy) -> Result<(), Trap> {
    if is_selected(cpu, op.r3) {
        cpu.store(cpu.address(op.a2), cpu.register::<W>(op.r1))?;
    }
    Ok(())
}

/// `SELR`, `SELGR`, `SELFHR`: loads the second operand if the mask selects the
/// condition code. Otherwise, the instruction loads the third operand.
///
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn select<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    let source = if is_selected(cpu, op.m4) { op.r2 } else { op.r3 };
    cpu.set_register(op.r1, cpu.register::<W>(source));
    Ok(())
}
