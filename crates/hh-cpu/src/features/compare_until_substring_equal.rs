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

//! The search for equal parts of two operands.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::long_operand::{AMOUNT, LengthSize, LongOperand};
use crate::program::Trap;

/// The search for equal parts of two operands.
#[derive(Clone, Copy, Debug)]
pub struct CompareUntilSubstringEqual;

impl<A: Arch> Feature<A> for CompareUntilSubstringEqual {
    fn name(&self) -> &'static str {
        "compare-until-substring-equal"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB257), "CUSE", compare_until_substring_equal);
    }
}

/// Removes the first byte of an operand and returns it. After the end of the
/// operand, it returns the padding byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `operand`: the operand.
/// - `pad`: the padding byte.
fn take_byte<A: Arch>(cpu: &mut Cpu<A>, operand: &mut LongOperand, pad: u8) -> Result<u8, Trap> {
    if operand.length == 0 {
        return Ok(pad);
    }
    let byte = cpu.fetch(operand.address)?;
    operand.address = cpu.wrap(operand.address.wrapping_add(1));
    operand.length -= 1;
    Ok(byte)
}

/// `CUSE`: compares bytes at the same offset in two operands, until a sequence of
/// equal bytes has the length in register 0. Register 1 contains the padding byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each register is the first of a pair.
fn compare_until_substring_equal<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let mut first = LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    let mut second = LongOperand::read(cpu, op.r2, LengthSize::AddressMode)?;
    let wanted: u8 = cpu.register(Register::new(0));
    let pad: u8 = cpu.register(Register::new(1));

    // The position of the last sequence of equal bytes, and its length.
    let mut start = (first, second);
    let mut equal = 0;
    let mut processed = 0;
    let condition = loop {
        if equal == wanted {
            break 0;
        }
        if first.length == 0 && second.length == 0 {
            break if equal > 0 { 1 } else { 2 };
        }
        // Do not stop in a sequence of equal bytes, because the next execution
        // starts to count from zero.
        if equal == 0 && processed >= AMOUNT {
            break 3;
        }
        if equal == 0 {
            start = (first, second);
        }
        let bytes = (take_byte(cpu, &mut first, pad)?, take_byte(cpu, &mut second, pad)?);
        equal = if bytes.0 == bytes.1 { equal + 1 } else { 0 };
        processed += 1;
    };
    // The registers show the start of the equal bytes, or the end.
    let (first, second) = if equal > 0 { start } else { (first, second) };
    first.write(cpu);
    second.write(cpu);
    cpu.psw.condition = condition;
    Ok(())
}
