// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that use the linkage stack.

use crate::cpu::Cpu;
use crate::format::{E, Register, Rre};
use crate::linkage_stack::{EntryKind, EntryUse, NewEntry, StackEntry, StackFormat};
use crate::operand::Word;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::translation::{AddressSpace, Authority, PrimarySpace, SecondTableEntry};

/// The bit of the system mask that requests interruptions for program events. A program
/// return does not change it.
const PROGRAM_EVENTS: u8 = 0x40;

/// `BAKR`: puts the state of the program on the linkage stack, and branches.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the return address, and `r2` contains the address
///   of the branch. Register 0 selects the next instruction.
pub(super) fn branch_and_stack<A: StackFormat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_stack(|space| {
        matches!(space, Psw::PRIMARY_SPACE_MODE | Psw::ACCESS_REGISTER_MODE)
    })?;
    let mut psw = cpu.psw;
    if op.r1.index() != 0 {
        psw.set_target::<A>(cpu.register(op.r1));
    }
    // The branch does not change the address mode.
    let next = cpu.psw.address;
    let target = if op.r2.index() != 0 { cpu.address_register(op.r2) } else { next };
    let called = target | (cpu.return_address() ^ next);
    let trace = if op.r2.index() != 0 {
        cpu.prepare_branch_trace(&Psw { address: target, ..cpu.psw })?
    } else {
        None
    };
    cpu.push_on_stack(&NewEntry { kind: EntryKind::Branch, psw, called })?;
    cpu.commit_trace(trace)?;
    if op.r2.index() != 0 {
        cpu.branch(target);
    }
    Ok(())
}

/// `EREG`, `EREGG`: loads general registers and access registers from the current entry of
/// the linkage stack.
///
/// - `W`: the part of each general register that changes.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the first and the last register.
pub(super) fn extract_stacked_registers<A: StackFormat, W: Word>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    let entry = cpu.current_entry(EntryUse::Inspect)?;
    entry.load_registers::<A, W>(cpu, op.r1, op.r2);
    Ok(())
}

/// `ESTA`: loads a part of the current entry of the linkage stack into a pair of
/// registers. The condition code tells the type of the entry.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the first register of the pair. The low byte of `r2`
///   selects the part.
pub(super) fn extract_stacked_state<A: StackFormat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_stack(|space| space != Psw::SECONDARY_SPACE_MODE)?;
    let part: u8 = cpu.register(op.r2);
    cpu.require_even(op.r1)?;
    let has_instances = cpu.instructions().has_facility(crate::translation::SPACE_NUMBER_REUSE);
    let last = match A::PSW_END {
        None => 3,
        Some(_) if !has_instances => 4,
        Some(_) => 5,
    };
    if part > last {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let entry = cpu.current_entry(EntryUse::Inspect)?;
    match (part, A::PSW_END) {
        (1, Some(end)) => {
            let psw = short_psw(entry.doubleword(StackEntry::PSW), entry.doubleword(end));
            cpu.set_pair(op.r1, psw);
        }
        (4, _) => cpu.set_quadword_register(op.r1, u128::from_be_bytes(entry.psw::<A>())),
        (5, _) => {
            let instances = entry.doubleword(StackEntry::INSTANCES);
            for (register, high) in [(op.r1, instances), (op.r1.next(), instances << 32)] {
                let low: u32 = cpu.register(register);
                cpu.set_register(register, high & !0xFFFF_FFFF | u64::from(low));
            }
        }
        _ => cpu.set_pair(op.r1, entry.doubleword(StackEntry::AUTHORITY + 8 * usize::from(part))),
    }
    cpu.psw.condition = match entry.kind {
        EntryKind::Branch => 0,
        EntryKind::Call => 1,
    };
    Ok(())
}

/// Changes a z/Architecture PSW into the ESA/390 format. The low bit tells that the address
/// does not fit.
///
/// - `state`: the first half of the PSW.
/// - `address`: the second half of the PSW.
fn short_psw(state: u64, address: u64) -> u64 {
    let is_cut = u64::from(address > 0x7FFF_FFFF);
    let low = state & 0x8000_0000 | address & 0x7FFF_FFFF | is_cut;
    (state >> 32 | 0x0008_0000) << 32 | low
}

/// `MSTA`: changes the field of the current entry of the linkage stack that a program can
/// use.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. `r1` is the first register of a pair.
pub(super) fn modify_stacked_state<A: StackFormat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_stack(|space| space != Psw::SECONDARY_SPACE_MODE)?;
    cpu.require_even(op.r1)?;
    let entry = cpu.current_entry(EntryUse::Inspect)?;
    cpu.modify_entry(&entry, cpu.pair(op.r1))
}

/// The parts of the state that only the return from a program call restores.
struct CallState {
    /// The key mask, the secondary space, the extended authorization index, and the
    /// primary space, 16 bits each.
    authority: u64,
    primary: PrimarySpace,
    secondary: AddressSpace,
}

/// `PR`: restores the state of the program from the linkage stack.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operands.
pub(super) fn program_return<A: StackFormat>(cpu: &mut Cpu<A>, _op: E) -> Result<(), Trap> {
    // Find each exception before the first change.
    let entry = cpu.current_entry(EntryUse::Return)?;
    let previous = cpu.examine_previous(&entry)?;
    let call = match entry.kind {
        EntryKind::Branch => None,
        EntryKind::Call => Some(read_call_state(cpu, &entry)?),
    };

    let events = cpu.psw.system_mask & PROGRAM_EVENTS;
    let (mut next, valid) = A::decode_psw(&entry.psw::<A>());
    next.system_mask = next.system_mask & !PROGRAM_EVENTS | events;
    cpu.trace_return(call.as_ref().map(|call| call.primary.space.number), &next)?;

    entry.load_registers::<A, u64>(cpu, Register::new(2), Register::new(14));
    cpu.remove_entry(&previous)?;
    let old = cpu.primary_space().space;
    let mut has_event = Ok(());
    if let Some(call) = call {
        let has_instances = cpu.uses_instances();
        cpu.set_primary_space(&call.primary, has_instances);
        cpu.set_secondary_space(&call.secondary, has_instances);
        let high = 0xFFFF_0000;
        cpu.control[3] = cpu.control[3] & !high | call.authority >> 32 & high;
        cpu.control[8] = cpu.control[8] & !high | call.authority & high;
        if call.primary.space.number != old.number {
            has_event = cpu.space_switch_event(&old);
        }
    }
    cpu.note_branch();
    let loaded = cpu.load_psw((next, valid));
    has_event.and(loaded)
}

/// Reads the address spaces for the return from a program call.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `entry`: the entry of the linkage stack.
fn read_call_state<A: StackFormat>(
    cpu: &mut Cpu<A>,
    entry: &StackEntry,
) -> Result<CallState, Trap> {
    let authority = entry.doubleword(StackEntry::AUTHORITY);
    let instances = entry.doubleword(StackEntry::INSTANCES);
    let (number, instance) = (authority as u16, instances as u32);
    let mut primary = cpu.primary_space();
    if number != primary.space.number {
        let space = find_space(cpu, number, instance, Authority::Primary)?;
        primary = cpu
            .primary_of_entry(number, &space)
            .map_err(|fault| cpu.space_exception(fault, number.into()))?;
    }
    primary.space.instance = instance;

    let (number, instance) = ((authority >> 32) as u16, (instances >> 32) as u32);
    let mut secondary = primary.space;
    if number != secondary.number {
        let space = find_space(cpu, number, instance, Authority::Secondary)?;
        // The index is the one of the program that gets control.
        if !cpu.is_authorized(primary.index, &space, Authority::Secondary)? {
            return Err(cpu.space_exception(ProgramCode::SECONDARY_AUTHORITY, number.into()));
        }
        secondary = cpu
            .space_of_entry(number, &space)
            .map_err(|fault| cpu.space_exception(fault, number.into()))?;
    }
    secondary.instance = instance;
    Ok(CallState { authority, primary, secondary })
}

/// Finds an address space that an entry of the linkage stack names.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `number`: the address-space number.
/// - `instance`: the instance number.
/// - `authority`: the use of the address space.
fn find_space<A: StackFormat>(
    cpu: &mut Cpu<A>,
    number: u16,
    instance: u32,
    authority: Authority,
) -> Result<SecondTableEntry, Trap> {
    cpu.require_number_translation()?;
    let space = cpu
        .translate_space_number(number)
        .map_err(|fault| cpu.space_exception(fault, number.into()))?;
    if cpu.uses_instances() && space.instance() != instance {
        return Err(cpu.instance_exception(authority));
    }
    Ok(space)
}
