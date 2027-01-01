// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers for real addresses, and for changes to the translation tables.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Rre, Rx};
use crate::operand::Word;
use crate::program::{ProgramCode, Trap};
use crate::translation::{Fault, Place};

/// `LRA`, `LRAY`, `LRAG`: loads the real address that the translation tables give for a
/// virtual address.
///
/// The condition code is 1, 2 or 3 if an entry of a table is not valid or not in the table.
/// The register then receives the address of that entry, or the program interruption code.
///
/// - `LONG`: true if the displacement has 20 bits.
/// - `WIDE`: true if the address has 64 bits in all address modes.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_real_address<A: Arch, const LONG: bool, const WIDE: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let result = cpu.map_from_tables(cpu.operand(op.a2));
    let (address, condition) = match result {
        Ok(mapping) => (Some(mapping.real), 0),
        Err(Fault { code, place }) => match place {
            Place::Error => return Err(code.into()),
            Place::Segment(entry) => (Some(entry), 1),
            Place::Page(entry) => (Some(entry), 2),
            Place::Length(entry) => (Some(entry), 3),
            Place::Region(_) | Place::Space => (None, 3),
        },
    };
    let is_wide = condition != 3 && (WIDE || cpu.psw.mode().is_64_bit());
    match (address, result) {
        (Some(address), _) if is_wide => cpu.set_register(op.r1, address),
        (Some(address), _) if address <= 0x7FFF_FFFF => cpu.set_register(op.r1, address as u32),
        (_, Ok(_)) => return Err(ProgramCode::SPECIAL_OPERATION.into()),
        (_, Err(fault)) => {
            cpu.set_register(op.r1, 0x8000_0000 | u32::from(fault.code.0));
            cpu.psw.condition = 3;
            return Ok(());
        }
    }
    cpu.psw.condition = condition;
    Ok(())
}

/// `CSP`, `CSPG`: replaces a storage operand if it is equal to the first operand. The
/// instruction can then delete the saved results of address translation in all CPUs.
///
/// - `W`: the type of the operands.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The register after `r1` contains the new value. The low two bits
///   of `r2` select the saved results, and the other bits are the address.
pub fn compare_and_swap_and_purge<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.require_even(op.r1)?;
    let mut at = cpu.register_operand(op.r2);
    let must_purge = at.address & 3 != 0;
    at.address &= !(W::SIZE - 1);
    let expected: W = cpu.register(op.r1);
    let old = cpu.compare_and_swap(at, expected, cpu.register(op.r1.next()))?;
    cpu.psw.condition = u8::from(old != expected);
    if old != expected {
        cpu.set_register(op.r1, old);
    } else if must_purge {
        cpu.purge_all_cpus();
    }
    Ok(())
}
