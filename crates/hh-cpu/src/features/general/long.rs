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

//! Instructions for character operands of 16 megabytes or less.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rr};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;
use crate::long_operand::{LengthSize, LongOperand, compare_long, move_long};
use crate::operation::compare_logical;
use crate::program::Trap;

/// Adds the instructions of this module.
///
/// - `set`: the installer.
pub(super) fn install<A: Arch>(set: &mut Installer<A>) {
    set.add(One(0x0E), "MVCL", move_character_long);
    set.add(One(0x0F), "CLCL", compare_character_long);
}

/// The two operands of a long instruction, and the padding byte.
struct Operands {
    first: LongOperand,
    second: LongOperand,
    pad: [u8; 1],
}

impl Operands {
    /// Reads the operands from the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the registers.
    fn read<A: Arch>(cpu: &Cpu<A>, op: Rr<false>) -> Result<Self, Trap> {
        let length: Register = op.r2.next();
        Ok(Self {
            first: LongOperand::read(cpu, op.r1, LengthSize::Bits24)?,
            second: LongOperand::read(cpu, op.r2, LengthSize::Bits24)?,
            pad: [(cpu.register::<u32>(length) >> 24) as u8],
        })
    }

    /// Returns true if the move can change a byte of the source before it reads
    /// the byte.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn is_destructive<A: Arch>(&self, cpu: &Cpu<A>) -> bool {
        if !cpu.is_same_space(self.first.location().space, self.second.location().space) {
            return false;
        }
        let common = self.first.length.min(self.second.length);
        let distance = cpu.wrap(self.first.address.wrapping_sub(self.second.address));
        (1..common).contains(&distance)
    }
}

/// `MVCL`: moves bytes, and then fills the remaining part of the first operand
/// with the padding byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each register is the first of a pair.
fn move_character_long<A: Arch>(cpu: &mut Cpu<A>, op: Rr<false>) -> Result<(), Trap> {
    let mut operands = Operands::read(cpu, op)?;
    if operands.is_destructive(cpu) {
        operands.first.write(cpu);
        operands.second.write(cpu);
        cpu.psw.condition = 3;
        return Ok(());
    }
    let condition = compare_logical(operands.first.length, operands.second.length);
    if !move_long(cpu, &mut operands.first, &mut operands.second, operands.pad)? {
        cpu.repeat_instruction();
    }
    cpu.psw.condition = condition;
    Ok(())
}

/// `CLCL`: compares bytes. The padding byte follows the shorter operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each register is the first of a pair.
fn compare_character_long<A: Arch>(cpu: &mut Cpu<A>, op: Rr<false>) -> Result<(), Trap> {
    let mut operands = Operands::read(cpu, op)?;
    match compare_long(cpu, &mut operands.first, &mut operands.second, operands.pad)? {
        Some(condition) => cpu.psw.condition = condition,
        None => cpu.repeat_instruction(),
    }
    Ok(())
}
