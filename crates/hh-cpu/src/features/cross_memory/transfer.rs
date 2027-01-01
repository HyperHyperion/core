// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that change the primary or the secondary address space.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rre, Sse};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::translation::{Authority, Fault, Place, PrimarySpace, SecondTableEntry};

/// The bit of an entry of the ASN second table that permits `PTI` and `SSAIR` in the
/// supervisor state only.
const CONTROLLED: u32 = 2;
/// The bit of an entry of the ASN second table that tells that the control program can use
/// the number again. `PT` and `SSAR` have no instance number, thus they cannot use it.
const REUSABLE: u32 = 1;

/// `EPAR`, `EPAIR`: reads the number of the primary address space.
///
/// - `INSTANCE`: true to read also the instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
pub(super) fn extract_primary<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    extract::<A, INSTANCE>(cpu, op.r1, 4)
}

/// `ESAR`, `ESAIR`: reads the number of the secondary address space.
///
/// - `INSTANCE`: true to read also the instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
pub(super) fn extract_secondary<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    extract::<A, INSTANCE>(cpu, op.r1, 3)
}

/// Copies the number of an address space from a control register to a general register.
///
/// - `INSTANCE`: true to copy also the instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the general register.
/// - `control`: the number of the control register.
fn extract<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    register: Register,
    control: usize,
) -> Result<(), Trap> {
    cpu.require_extraction_authority()?;
    let value = cpu.control[control] & 0xFFFF_FFFF_0000_FFFF;
    if INSTANCE {
        cpu.set_register(register, value);
    } else {
        cpu.set_register(register, value as u32);
    }
    Ok(())
}

/// Finds an address space that the program names with a number in a register. It causes an
/// exception if the program is not permitted to use the address space.
///
/// - `INSTANCE`: true if the high half of the register contains an instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `authority`: the use of the address space.
fn find_space<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    register: Register,
    authority: Authority,
) -> Result<SecondTableEntry, Trap> {
    let value: u64 = cpu.register(register);
    let number = value as u16;
    let entry = cpu
        .translate_space_number(number)
        .map_err(|fault| cpu.space_exception(fault, number.into()))?;
    let has = |bit: u32| entry.words[1] & bit != 0;
    let is_prevented = if INSTANCE {
        has(CONTROLLED) && cpu.psw.has_state(Psw::PROBLEM)
    } else {
        has(REUSABLE) && cpu.uses_instances()
    };
    if is_prevented {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    if INSTANCE && entry.instance() != (value >> 32) as u32 {
        return Err(cpu.instance_exception(authority));
    }
    if !cpu.is_authorized(cpu.primary_space().index, &entry, authority)? {
        let code = match authority {
            Authority::Primary => ProgramCode::PRIMARY_AUTHORITY,
            Authority::Secondary => ProgramCode::SECONDARY_AUTHORITY,
        };
        return Err(cpu.space_exception(code, number.into()));
    }
    Ok(entry)
}

/// `SSAR`, `SSAIR`: changes the secondary address space.
///
/// - `INSTANCE`: true if the program also gives an instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. `r1` contains the number of the address space.
pub(super) fn set_secondary<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    cpu.require_number_translation()?;
    cpu.require_translation()?;
    let number = cpu.register::<u32>(op.r1) as u16;
    let primary = cpu.primary_space().space;
    let space = if number == primary.number {
        primary
    } else {
        let entry = find_space::<A, INSTANCE>(cpu, op.r1, Authority::Secondary)?;
        cpu.space_of_entry(number, &entry)
            .map_err(|fault| cpu.space_exception(fault, number.into()))?
    };
    cpu.trace_secondary_space(INSTANCE, number)?;
    cpu.set_secondary_space(&space, INSTANCE || cpu.uses_instances());
    Ok(())
}

/// `PT`, `PTI`: branches to a program in a different address space, usually to return
/// from a program call.
///
/// - `INSTANCE`: true if the program also gives an instance number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains a key mask and the number of the address space.
///   `r2` contains the address. Its low bit selects the problem state.
pub(super) fn program_transfer<A: Arch, const INSTANCE: bool>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    cpu.require_translation()?;
    if cpu.psw.space != Psw::PRIMARY_SPACE_MODE {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    cpu.linkage_designation()?;
    let authority: u32 = cpu.register(op.r1);
    let (key_mask, number) = (authority & 0xFFFF_0000, authority as u16);
    let operand: u64 = cpu.register(op.r2);
    let is_problem_state = operand & 1 != 0;
    if !is_problem_state {
        cpu.require_supervisor()?;
    }
    let target = if cpu.psw.mode().is_64_bit() { operand & !1 } else { operand & 0xFFFF_FFFE };
    let is_24_bit =
        !cpu.psw.mode().is_64_bit() && !(A::HAS_31_BIT_MODE && target & 0x8000_0000 != 0);
    if is_24_bit && target > 0xFF_FFFF {
        return Err(ProgramCode::SPECIFICATION.into());
    }

    let has_instances = INSTANCE || cpu.uses_instances();
    let old = cpu.primary_space().space;
    let is_different = number != old.number;
    let mut primary = cpu.primary_space();
    if is_different {
        cpu.require_number_translation()?;
        let entry = find_space::<A, INSTANCE>(cpu, op.r1, Authority::Primary)?;
        primary = cpu
            .primary_of_entry(number, &entry)
            .map_err(|fault| cpu.space_exception(fault, number.into()))?;
    }
    cpu.trace_transfer(INSTANCE, number, operand)?;
    if is_different {
        cpu.set_primary_space(&primary, has_instances);
    }
    cpu.branch_in_mode(target);
    cpu.psw.state &= !Psw::PROBLEM;
    if is_problem_state {
        cpu.psw.state |= Psw::PROBLEM;
    }
    cpu.control[3] &= !0xFFFF_0000 | u64::from(key_mask);
    let primary = cpu.primary_space().space;
    cpu.set_secondary_space(&primary, has_instances);
    if is_different { cpu.space_switch_event(&old) } else { Ok(()) }
}

/// The operand of `LASP`.
#[derive(Clone, Copy, Debug)]
struct Parameters {
    /// The key mask and the number of the secondary space.
    secondary: u32,
    /// The instance number of the secondary space.
    secondary_instance: u32,
    /// The authorization index and the number of the primary space.
    primary: u32,
    /// The instance number of the primary space.
    primary_instance: u32,
}

impl Parameters {
    /// Reads the operand.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the operands of the instruction.
    fn fetch<A: Arch>(cpu: &mut Cpu<A>, op: Sse) -> Result<Self, Trap> {
        let at = cpu.operand(op.a1);
        cpu.require_alignment(at.address, 8)?;
        let halves = |value: u64| ((value >> 32) as u32, value as u32);
        let first = halves(cpu.fetch(at)?);
        if !cpu.uses_instances() {
            let (secondary, primary) = first;
            return Ok(Self { secondary, secondary_instance: 0, primary, primary_instance: 0 });
        }
        let (primary_instance, primary) = halves(cpu.fetch(cpu.after(at, 8))?);
        let (secondary_instance, secondary) = first;
        Ok(Self { secondary, secondary_instance, primary, primary_instance })
    }
}

/// `LASP`: changes the primary and the secondary address space.
///
/// Condition code 1 tells that the primary space is not available, and 2 that the
/// secondary space is not available. Condition code 3 tells that the control program
/// requested an interruption for a change of the primary space.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low bits of the second address select options.
pub(super) fn load_parameters<A: Arch>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.require_number_translation()?;
    let options = cpu.address(op.a2);
    let has = |option: u64| options & option != 0;
    let (always_translate, use_given_index, keep_secondary) = (has(4), has(2), has(1));
    let parameters = Parameters::fetch(cpu, op)?;
    let has_instances = cpu.uses_instances();

    let old = cpu.primary_space();
    let number = parameters.primary as u16;
    let mut primary = old;
    if always_translate || number != old.space.number {
        let found = find_primary(cpu, number, parameters.primary_instance);
        let Some(found) = available(found)? else {
            cpu.psw.condition = 1;
            return Ok(());
        };
        if (old.space.designation | found.space.designation) & A::SPACE_SWITCH_EVENT != 0 {
            cpu.psw.condition = 3;
            return Ok(());
        }
        primary = found;
    }
    if use_given_index {
        primary.index = (parameters.primary >> 16) as u16;
    }

    let number = parameters.secondary as u16;
    let current = cpu.secondary_space();
    let secondary = if number == primary.space.number {
        primary.space
    } else if !always_translate && keep_secondary && number == current.number {
        current
    } else {
        let find = || -> Result<_, Fault> {
            let entry = cpu.translate_space_number(number)?;
            let space = cpu.space_of_entry(number, &entry)?;
            let is_permitted =
                keep_secondary || cpu.is_authorized(primary.index, &entry, Authority::Secondary)?;
            let is_instance = !has_instances || space.instance == parameters.secondary_instance;
            Ok((is_permitted && is_instance).then_some(space))
        };
        let Some(space) = available(find().transpose())? else {
            cpu.psw.condition = 2;
            return Ok(());
        };
        space
    };
    cpu.set_primary_space(&primary, has_instances);
    cpu.set_secondary_space(&secondary, has_instances);
    let key_mask = u64::from(parameters.secondary & 0xFFFF_0000);
    cpu.control[3] = cpu.control[3] & !0xFFFF_0000 | key_mask;
    cpu.psw.condition = 0;
    Ok(())
}

/// Finds the new primary address space for `LASP`. It returns `None` if the instance
/// number is not correct.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `number`: the address-space number.
/// - `instance`: the instance number.
fn find_primary<A: Arch>(
    cpu: &Cpu<A>,
    number: u16,
    instance: u32,
) -> Option<Result<PrimarySpace, Fault>> {
    let find = || {
        let entry = cpu.translate_space_number(number)?;
        cpu.primary_of_entry(number, &entry)
    };
    match find() {
        Ok(found) if cpu.uses_instances() && found.space.instance != instance => None,
        result => Some(result),
    }
}

/// Changes a fault that only tells that an address space is not available into `None`. A
/// different fault causes an exception.
///
/// - `found`: the address space, or the fault.
fn available<T>(found: Option<Result<T, Fault>>) -> Result<Option<T>, Trap> {
    match found {
        Some(Err(fault)) if fault.place == Place::Error => Err(fault.into()),
        Some(Err(_)) | None => Ok(None),
        Some(Ok(space)) => Ok(Some(space)),
    }
}
