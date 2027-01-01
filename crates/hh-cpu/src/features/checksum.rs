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

//! The checksum that the Internet protocols use.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rre;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::long_operand::{AMOUNT, LengthSize, LongOperand};
use crate::program::Trap;

/// The checksum that the Internet protocols use.
#[derive(Clone, Copy, Debug)]
pub struct Checksum;

impl<A: Arch> Feature<A> for Checksum {
    fn name(&self) -> &'static str {
        "checksum"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB241), "CKSM", checksum);
    }
}

/// `CKSM`: adds the words of the second operand to the first operand. It also
/// adds each carry. Zeros follow an operand that does not end at a full word.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the first of a pair.
fn checksum<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let mut operand = LongOperand::read(cpu, op.r2, LengthSize::AddressMode)?;
    let mut processed = 0;
    while operand.length > 0 && processed < AMOUNT {
        let part = operand.part();
        let mut bytes = [0; 256];
        cpu.fetch_bytes(operand.location(), &mut bytes[..part as usize])?;

        // A part has 64 words or less. Thus the sum always fits, and the function
        // can add the carries at the end.
        let (words, _) = bytes[..part.next_multiple_of(4) as usize].as_chunks();
        let sum = words
            .iter()
            .map(|&word| u64::from(u32::from_be_bytes(word)))
            .fold(u64::from(cpu.register::<u32>(op.r1)), |sum, word| sum + word);
        let folded = (sum >> 32) + (sum & 0xFFFF_FFFF);
        cpu.set_register(op.r1, ((folded >> 32) + folded) as u32);

        operand.advance(cpu, part);
        processed += part;
    }
    cpu.psw.condition = if operand.length > 0 { 3 } else { 0 };
    Ok(())
}
