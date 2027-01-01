// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that store the facility list: `STFL` and `STFLE`.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::Trap;

/// The place in the prefix area where `STFL` stores the facility list.
const FACILITY_LIST: u64 = 0xC8;

/// The instructions that store the facility list. The list contains the facility
/// bits of each feature that is on.
#[derive(Clone, Copy, Debug)]
pub struct FacilityList;

impl<A: Arch> Feature<A> for FacilityList {
    fn name(&self) -> &'static str {
        "facility-list"
    }

    fn facilities(&self) -> &'static [u16] {
        &[7]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB2B0), "STFLE", store_facility_list_extended);
        set.add(Two(0xB2B1), "STFL", store_facility_list);
    }
}

/// `STFLE`: stores as much of the facility list as the program has space for.
///
/// Register 0 contains the number of doublewords minus one. The instruction
/// changes it to the number that the full list needs, minus one.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_facility_list_extended<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let address = cpu.address(op.a2);
    cpu.require_alignment(address, 8)?;
    let list = *cpu.instructions().facilities();
    let needed = list.iter().rposition(|&part| part != 0).unwrap_or(0) + 1;
    let length = Register::new(0);
    let available = usize::from(cpu.register::<u8>(length)) + 1;

    let mut bytes = [0; 32];
    for (target, part) in bytes.as_chunks_mut().0.iter_mut().zip(list) {
        *target = part.to_be_bytes();
    }
    cpu.store_bytes(address, &bytes[..needed.min(available) * 8])?;
    let others = cpu.register::<u32>(length) & 0xFFFF_FF00;
    cpu.set_register(length, others | (needed - 1) as u32);
    cpu.psw.condition = if available < needed { 3 } else { 0 };
    Ok(())
}

/// `STFL`: stores the first 32 bits of the facility list in the prefix area.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the operand. The instruction ignores it.
fn store_facility_list<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let list = (cpu.instructions().facilities()[0] >> 32) as u32;
    cpu.store_in_prefix(FACILITY_LIST, list);
    Ok(())
}
