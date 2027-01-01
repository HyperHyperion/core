// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The N3 instructions: 32-bit instructions that z/Architecture introduced, and that
//! ESA/390 machines of the same generation also have.

use super::handlers::{
    divide_logical, is_selected, load_reversed, multiply_logical, rotate, save_return_address,
    store_reversed,
};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Ril, Rre, Rxy};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, Six, Two};
use crate::operation::calculate_with_carry;
use crate::program::Trap;

/// The N3 instructions.
#[derive(Clone, Copy, Debug)]
pub struct N3Instructions;

impl<A: Arch> Feature<A> for N3Instructions {
    fn name(&self) -> &'static str {
        "n3-instructions"
    }

    fn facilities(&self) -> &'static [u16] {
        &[0]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB91F), "LRVR", load_reversed::<A, Rre, u32>);
        set.add(Six(0xE3, 0x1E), "LRV", load_reversed::<A, Rxy, u32>);
        set.add(Six(0xE3, 0x1F), "LRVH", load_reversed::<A, Rxy, u16>);
        set.add(Six(0xE3, 0x3E), "STRV", store_reversed::<A, u32>);
        set.add(Six(0xE3, 0x3F), "STRVH", store_reversed::<A, u16>);

        set.add(Two(0xB996), "MLR", multiply_logical::<A, Rre, u32>);
        set.add(Six(0xE3, 0x96), "ML", multiply_logical::<A, Rxy, u32>);
        set.add(Two(0xB997), "DLR", divide_logical::<A, Rre, u32>);
        set.add(Six(0xE3, 0x97), "DL", divide_logical::<A, Rxy, u32>);
        set.add(Two(0xB998), "ALCR", calculate_with_carry::<A, Rre, u32, false>);
        set.add(Six(0xE3, 0x98), "ALC", calculate_with_carry::<A, Rxy, u32, false>);
        set.add(Two(0xB999), "SLBR", calculate_with_carry::<A, Rre, u32, true>);
        set.add(Six(0xE3, 0x99), "SLB", calculate_with_carry::<A, Rxy, u32, true>);
        set.add(Six(0xEB, 0x1D), "RLL", rotate::<A, u32>);

        set.add(Nibble(0xC0, 0x0), "LARL", load_address_relative_long);
        set.add(Nibble(0xC0, 0x4), "BRCL", branch_relative_on_condition_long);
        set.add(Nibble(0xC0, 0x5), "BRASL", branch_relative_and_save_long);
        set.add(Two(0xB98D), "EPSW", extract_psw);
    }
}

/// `LARL`: writes an address relative to the instruction to a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_address_relative_long<A: Arch>(cpu: &mut Cpu<A>, op: Ril) -> Result<(), Trap> {
    cpu.set_address_register(op.r1, cpu.relative_address(op.i2));
    Ok(())
}

/// `BRCL`: branches if the mask selects the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the mask.
fn branch_relative_on_condition_long<A: Arch>(cpu: &mut Cpu<A>, op: Ril) -> Result<(), Trap> {
    if is_selected(cpu, op.r1) {
        cpu.branch_relative(op.i2);
    }
    Ok(())
}

/// `BRASL`: saves the return address and branches.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_relative_and_save_long<A: Arch>(cpu: &mut Cpu<A>, op: Ril) -> Result<(), Trap> {
    save_return_address(cpu, op.r1);
    cpu.branch_relative(op.i2);
    Ok(())
}

/// `EPSW`: writes the first two words of the PSW to registers. If the second
/// operand is register 0, the instruction writes only the first word.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn extract_psw<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let mut psw = [0; 16];
    A::encode_psw(&cpu.psw, cpu.length, &mut psw);
    let word = |start: usize| psw[start..start + 4].iter().fold(0, |w, &b| w << 8 | u32::from(b));
    cpu.set_register(op.r1, word(0));
    if op.r2.index() != 0 {
        cpu.set_register(op.r2, word(4));
    }
    Ok(())
}
