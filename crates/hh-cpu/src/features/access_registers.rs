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

//! The instructions for access registers.
//!
//! An access register selects the address space of an operand. This version does
//! not use them for that purpose, because it does not translate addresses.

use super::handlers::{fetch_multiple, put_multiple};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Rre, Rs, Rx};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::program::Trap;

/// The instructions for access registers.
#[derive(Clone, Copy, Debug)]
pub struct AccessRegisters;

impl<A: Arch> Feature<A> for AccessRegisters {
    fn name(&self) -> &'static str {
        "access-registers"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0x51), "LAE", load_address_extended::<A, false>);
        set.add(One(0x9A), "LAM", load_access_multiple::<A, false>);
        set.add(One(0x9B), "STAM", store_access_multiple::<A, false>);
        set.add(Two(0xB24D), "CPYA", |cpu: &mut Cpu<A>, op: Rre| {
            cpu.set_access_register(op.r1, cpu.access_register(op.r2));
            Ok(())
        });
        set.add(Two(0xB24E), "SAR", |cpu: &mut Cpu<A>, op: Rre| {
            cpu.set_access_register(op.r1, cpu.register(op.r2));
            Ok(())
        });
        set.add(Two(0xB24F), "EAR", |cpu: &mut Cpu<A>, op: Rre| {
            cpu.set_register(op.r1, cpu.access_register(op.r2));
            Ok(())
        });
    }
}

/// `LAE`, `LAEY`: writes the operand address to a general register, and its
/// address space to the access register with the same number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_address_extended<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    let space = match cpu.psw.space >> 6 {
        // Primary, secondary and home space have fixed numbers.
        0 => 0,
        2 => 1,
        3 => 2,
        _ if op.a2.base.index() == 0 => 0,
        _ => cpu.access_register(op.a2.base),
    };
    cpu.set_address_register(op.r1, cpu.address(op.a2));
    cpu.set_access_register(op.r1, space);
    Ok(())
}

/// `LAM`, `LAMY`: loads access registers from consecutive storage.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_access_multiple<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    cpu.require_alignment(cpu.address(op.a2), 4)?;
    for (register, value) in fetch_multiple::<A, u32, LONG>(cpu, op)? {
        cpu.set_access_register(register, value);
    }
    Ok(())
}

/// `STAM`, `STAMY`: stores access registers in consecutive storage.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_access_multiple<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    cpu.require_alignment(cpu.address(op.a2), 4)?;
    put_multiple(cpu, op, Cpu::access_register)
}
