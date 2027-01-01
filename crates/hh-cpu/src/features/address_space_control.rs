// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that select the address space of the operands.

use super::handlers::insert_byte;
use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Rre, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::translation::Mapping;

/// The instructions that select the address space of the operands.
#[derive(Clone, Copy, Debug)]
pub struct AddressSpaceControl;

impl<A: Arch> Feature<A> for AddressSpaceControl {
    fn name(&self) -> &'static str {
        "address-space-control"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB219), "SAC", set_address_space_control);
        set.add(Two(0xB224), "IAC", insert_address_space_control);
        set.add(Two(0xB223), "IVSK", insert_virtual_storage_key);
    }
}

/// The instruction `SACF`. S/370 does not have it. On a real machine, it is faster
/// than `SAC`, because it does not synchronize the CPU.
#[derive(Clone, Copy, Debug)]
pub struct AddressSpaceControlFast;

impl<A: Arch> Feature<A> for AddressSpaceControlFast {
    fn name(&self) -> &'static str {
        "address-space-control-fast"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-space-control"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB279), "SACF", set_address_space_control);
    }
}

/// Changes the address-space control of the PSW into the number that instructions use:
/// 0 for the primary space, 1 for the secondary space, 2 for the access registers, and 3
/// for the home space. The two bits change places.
///
/// - `space`: the value of [`Psw::space`].
fn space_number(space: u8) -> u8 {
    space >> 7 | space >> 5 & 2
}

/// Causes an exception if address translation is off.
///
/// - `cpu`: the CPU that executes the instruction.
fn require_translation<A: Arch>(cpu: &Cpu<A>) -> Result<(), Trap> {
    if A::translates(&cpu.psw) { Ok(()) } else { Err(ProgramCode::SPECIAL_OPERATION.into()) }
}

/// Causes an exception if translation is off, or if the program does not have the
/// authority to read the state of the CPU.
///
/// - `cpu`: the CPU that executes the instruction.
fn require_extraction_authority<A: Arch>(cpu: &Cpu<A>) -> Result<(), Trap> {
    require_translation(cpu)?;
    if cpu.control[0] & Cr0::EXTRACTION_AUTHORITY != 0 {
        return Ok(());
    }
    cpu.require_supervisor()
}

/// `SAC`, `SACF`: selects the address space of the operands.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. Bits of its address are the number of the address space.
fn set_address_space_control<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let number = (cpu.address(op.a2) >> 8 & 0xF) as u8;
    require_translation(cpu)?;
    if cpu.control[0] & Cr0::SECONDARY_SPACE == 0 {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    match number {
        0 | 1 => {}
        2 | 3 if !A::HAS_HOME_SPACE => return Err(ProgramCode::SPECIFICATION.into()),
        2 if A::has_access_register_mode(cpu.control[0]) => {}
        2 => return Err(ProgramCode::SPECIAL_OPERATION.into()),
        3 => cpu.require_supervisor()?,
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    }
    let old = cpu.psw.space;
    cpu.psw.space = number << 7 | (number & 2) << 5;

    // The control program can request an interruption for a change to or from the home
    // space.
    let is_home = cpu.psw.space == Psw::HOME_SPACE_MODE;
    let has_event = |control: usize| cpu.control[control] & A::SPACE_SWITCH_EVENT != 0;
    if is_home != (old == Psw::HOME_SPACE_MODE) && (has_event(1) || has_event(13)) {
        // The interruption tells the number of the address space that the program used.
        let (space, control) = if is_home { (cpu.control[4] & 0xFFFF, 1) } else { (0, 13) };
        cpu.translation_address = space | if has_event(control) { 0x8000_0000 } else { 0 };
        return Err(ProgramCode::SPACE_SWITCH.into());
    }
    Ok(())
}

/// `IAC`: inserts the number of the address space of the operands into a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn insert_address_space_control<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    require_extraction_authority(cpu)?;
    let number = space_number(cpu.psw.space);
    let value: u32 = cpu.register(op.r1);
    cpu.set_register(op.r1, value & !0xFF00 | u32::from(number) << 8);
    cpu.psw.condition = number;
    Ok(())
}

/// `IVSK`: inserts the access-control bits of a storage key into a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` contains a virtual address.
fn insert_virtual_storage_key<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    require_extraction_authority(cpu)?;
    let at = cpu.register_operand(op.r2);
    let Mapping { real, .. } =
        cpu.map(at).map_err(|fault| cpu.translation_exception(fault, at, None))?;
    let absolute = cpu.absolute_in_storage(real)?;
    let key = cpu.storage().keys().get(absolute, A::KEY_BLOCK).bits() & 0xF8;
    cpu.set_register(op.r1, insert_byte(cpu.register::<u32>(op.r1), key.into()));
    Ok(())
}
