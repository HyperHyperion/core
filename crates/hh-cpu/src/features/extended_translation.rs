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

//! Translation of long operands, and conversion between UTF-8 and UTF-16.

use super::handlers::convert_characters;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::long_operand::{AMOUNT, LengthSize, LongOperand};
use crate::program::Trap;
use crate::search::find;
use crate::unicode::{Utf8, Utf16};

/// Translation of long operands, and conversion between UTF-8 and UTF-16.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedTranslation;

impl<A: Arch> Feature<A> for ExtendedTranslation {
    fn name(&self) -> &'static str {
        "extended-translation"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB2A5), "TRE", translate_extended);
        set.add(Two(0xB2A6), "CU21", convert_characters::<A, Utf16, Utf8>);
        set.add(Two(0xB2A7), "CU12", convert_characters::<A, Utf8, Utf16>);
    }
}

/// `TRE`: replaces each byte by the table byte that it selects. It stops before a
/// byte that is equal to the low byte of register 0.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the first of a pair. `r2` contains the address of
///   the table.
fn translate_extended<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let mut operand = LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    let stop: u8 = cpu.register(Register::new(0));
    cpu.psw.condition = 0;
    if operand.length == 0 {
        return Ok(());
    }
    let mut table = [0; 256];
    cpu.fetch_bytes(cpu.register_operand(op.r2), &mut table)?;

    let mut buffer = [0; 256];
    let mut processed = 0;
    while operand.length > 0 {
        if processed >= AMOUNT {
            cpu.psw.condition = 3;
            break;
        }
        let bytes = &mut buffer[..operand.part() as usize];
        cpu.fetch_bytes(operand.location(), bytes)?;
        let count = find(bytes, |byte| byte == stop).unwrap_or(bytes.len());
        for byte in &mut bytes[..count] {
            *byte = table[usize::from(*byte)];
        }
        if count > 0 {
            cpu.store_bytes(operand.location(), &bytes[..count])?;
        }
        operand.advance(cpu, count as u64);
        if count < bytes.len() {
            cpu.psw.condition = 1;
            break;
        }
        processed += count as u64;
    }
    Ok(())
}
