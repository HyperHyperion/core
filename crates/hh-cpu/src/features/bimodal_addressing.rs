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

//! The change between the 24-bit and the 31-bit address mode.
//!
//! In z/Architecture, the instructions also select the 64-bit mode.

use super::handlers::save_return_address;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{E, Register, Rr};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::program::{ProgramCode, Trap};
use crate::psw::{AddressMode, Psw};

/// The change between the 24-bit and the 31-bit address mode.
#[derive(Clone, Copy, Debug)]
pub struct BimodalAddressing;

impl<A: Arch> Feature<A> for BimodalAddressing {
    fn name(&self) -> &'static str {
        "bimodal-addressing"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0x0B), "BSM", branch_and_set_mode);
        set.add(One(0x0C), "BASSM", branch_save_and_set_mode);
        set.add(Two(0x010B), "TAM", test_addressing_mode);
        set.add(Two(0x010C), "SAM24", set_addressing_mode::<A, 24>);
        set.add(Two(0x010D), "SAM31", set_addressing_mode::<A, 31>);
    }
}

/// Returns the PSW after a branch to the address in a register, which also selects the
/// address mode. It returns `None` for register 0, because there is then no branch.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
fn psw_after_branch<A: Arch>(cpu: &Cpu<A>, register: Register) -> Option<Psw> {
    (register.index() != 0).then(|| {
        let mut next = cpu.psw;
        next.set_target::<A>(cpu.register(register));
        next
    })
}

/// `BSM`: inserts the address mode into a register, and branches with the mode
/// that a different register contains. Register 0 stops each of the two
/// functions.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_and_set_mode<A: Arch>(cpu: &mut Cpu<A>, op: Rr) -> Result<(), Trap> {
    // The two operands can be the same register. Thus read it first.
    let next = psw_after_branch(cpu, op.r2);
    if let Some(next) = &next {
        cpu.trace_mode_switch(next)?;
    }
    if op.r1.index() != 0 {
        let link: u32 = cpu.register(op.r1);
        let link = match cpu.psw.mode() {
            AddressMode::Bits64 => link | 1,
            AddressMode::Bits31 => link | 0x8000_0000,
            AddressMode::Bits24 => link & 0x7FFF_FFFF,
        };
        cpu.set_register(op.r1, link);
    }
    if let Some(next) = next {
        cpu.branch_to(next);
    }
    Ok(())
}

/// `BASSM`: saves the return address with the address mode, and branches with the
/// mode that a register contains.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_save_and_set_mode<A: Arch>(cpu: &mut Cpu<A>, op: Rr) -> Result<(), Trap> {
    let next = psw_after_branch(cpu, op.r2);
    if let Some(next) = &next {
        cpu.trace_branch_and_mode(next)?;
    }
    save_return_address(cpu, op.r1);
    if cpu.psw.mode().is_64_bit() {
        let link: u64 = cpu.register(op.r1);
        cpu.set_register(op.r1, link | 1);
    }
    if let Some(next) = next {
        cpu.branch_to(next);
    }
    Ok(())
}

/// `TAM`: sets the condition code to show the address mode.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operands.
fn test_addressing_mode<A: Arch>(cpu: &mut Cpu<A>, _op: E) -> Result<(), Trap> {
    cpu.psw.condition = match cpu.psw.mode() {
        AddressMode::Bits24 => 0,
        AddressMode::Bits31 => 1,
        AddressMode::Bits64 => 3,
    };
    Ok(())
}

/// `SAM24`, `SAM31`, `SAM64`: changes the address mode. The address of the next
/// instruction must fit in the new mode.
///
/// - `BITS`: the size of the address: 24, 31 or 64.
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operands.
pub fn set_addressing_mode<A: Arch, const BITS: u8>(cpu: &mut Cpu<A>, _op: E) -> Result<(), Trap> {
    let mode = match BITS {
        24 => AddressMode::Bits24,
        31 => AddressMode::Bits31,
        _ => AddressMode::Bits64,
    };
    if cpu.psw.address & !mode.mask() != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let mut next = cpu.psw;
    next.set_mode(mode);
    cpu.trace_mode_switch(&next)?;
    cpu.psw = next;
    Ok(())
}
