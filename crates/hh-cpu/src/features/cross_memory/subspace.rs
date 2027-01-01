// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that use the dispatchable-unit control table: the branch to a
//! subspace, and the branch to a program with less authority.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::features::handlers::save_return_address;
use crate::format::Rre;
use crate::program::{ProgramCode, Trap};
use crate::psw::{InvalidPsw, Psw};
use crate::translation::SUBSPACE_GROUP;

/// The bit in an entry of the ASN second table that tells that the address space is the
/// base space of a subspace group.
const BASE_SPACE: u32 = 1;

/// `BSG`: branches to a subspace of the address space, or to the base space.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the register for the return address, or register 0.
///   `r2` contains the address, and the access register `r2` selects the subspace.
pub(super) fn branch_in_subspace_group<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let has_function = A::has_address_space_function(cpu.control[0]);
    if !A::translates(&cpu.psw) || !has_function {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let mut unit = cpu.dispatchable_unit_for_update()?;
    let base = unit.base_space();
    if cpu.control[5] & 0x7FFF_FFC0 != base {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let token = if op.r2.index() == 0 { 0 } else { cpu.access_register(op.r2) };
    let space = match token {
        0 => cpu.second_table_entry(base as u32, true),
        1 if unit.subspace() == 0 => return Err(ProgramCode::SPECIAL_OPERATION.into()),
        1 => cpu.last_subspace(&unit),
        _ => cpu.find_address_space(token, None).map(|(space, _)| space),
    };
    let space = space.inspect_err(|_| cpu.access_identification = op.r2.number())?;
    let designation = A::designation_of(&space.words);
    let is_base = space.address == base && token != 1;
    if !is_base && token != 1 {
        let is_subspace = designation & SUBSPACE_GROUP != 0 && space.words[0] & BASE_SPACE == 0;
        if !is_subspace {
            return Err(ProgramCode::SPECIAL_OPERATION.into());
        }
    }

    let next = cpu.psw_in_mode(cpu.register(op.r2));
    cpu.trace_subspace(token, &next)?;
    cpu.control[1] =
        if is_base { designation } else { Cpu::<A>::merge_subspace(cpu.control[1], &space) };
    // The table already contains the base space and the last subspace.
    if is_base || token == 1 {
        unit.set_subspace_active(!is_base);
    } else {
        unit.set_subspace(space.address, space.words[5]);
    }
    cpu.store_dispatchable_unit(&unit, [1, 3])?;
    let primary = cpu.primary_space().space;
    cpu.set_secondary_space(&primary, cpu.uses_instances());

    if op.r1.index() != 0 {
        save_return_address(cpu, op.r1);
    }
    cpu.branch_to(next);
    Ok(())
}

/// The program has less authority until the next `BSA`.
const REDUCED_AUTHORITY: u32 = 8;
/// The program was in the problem state.
const PROBLEM: u32 = 1;

/// `BSA`: branches to a program with less authority, and saves the authority of this
/// program. The next `BSA` restores the authority and returns.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. For the first branch, `r1` contains the new key and the new key
///   mask, and `r2` contains the address. For the return, `r2` is register 0.
pub(super) fn branch_and_set_authority<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    if !A::has_address_space_function(cpu.control[0]) {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let mut unit = cpu.dispatchable_unit_for_update()?;
    // The places of the authority and of the two words of the return address.
    let (authority, high, low) = if A::PSW_SIZE == 16 { (5, Some(8), 9) } else { (9, None, 8) };
    let state = unit.words[authority];
    let is_return = state & REDUCED_AUTHORITY != 0;
    if is_return != (op.r2.index() == 0) {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let is_64_bit = cpu.psw.mode().is_64_bit();

    if !is_return {
        let given: u32 = cpu.register(op.r1);
        let key = given as u8 & 0xF0;
        cpu.require_key(key)?;
        let is_problem_state = cpu.psw.has_state(Psw::PROBLEM);
        let key_mask = cpu.control[3] as u32 & 0xFFFF_0000;
        unit.words[authority] = key_mask
            | u32::from(cpu.psw.key)
            | REDUCED_AUTHORITY
            | if is_problem_state { PROBLEM } else { 0 };
        let target: u64 = cpu.register(op.r2);
        cpu.trace_branch_in_mode(target)?;
        let link = if is_64_bit { cpu.psw.address } else { cpu.return_address() };
        unit.words[low] = link as u32;
        if let Some(high) = high {
            unit.words[high] = (link >> 32) as u32;
        }
        cpu.store_dispatchable_unit(&unit, [authority, low].into_iter().chain(high))?;
        cpu.psw.key = key;
        cpu.control[3] &= !0xFFFF_0000 | u64::from(given);
        cpu.psw.state |= Psw::PROBLEM;
        cpu.branch_in_mode(target);
        return Ok(());
    }

    let address =
        high.map_or(0, |high| u64::from(unit.words[high]) << 32) | u64::from(unit.words[low]);
    cpu.trace_branch_in_mode(address)?;
    unit.words[authority] = state & !REDUCED_AUTHORITY;
    cpu.store_dispatchable_unit(&unit, [authority])?;
    if op.r1.index() != 0 {
        save_return_address(cpu, op.r1);
    }
    cpu.branch_in_mode(address);
    cpu.control[3] = cpu.control[3] & !0xFFFF_0000 | u64::from(state & 0xFFFF_0000);
    let mut psw = Psw { key: state as u8 & 0xF0, ..cpu.psw };
    psw.state &= !Psw::PROBLEM;
    if state & PROBLEM != 0 {
        psw.state |= Psw::PROBLEM;
    }
    // The program can change the return address. It can then be not valid.
    psw.address = if is_64_bit { address } else { address & 0x7FFF_FFFF };
    let is_valid = psw.address & 1 == 0 && psw.address_fits();
    cpu.replace_psw((psw, if is_valid { Ok(()) } else { Err(InvalidPsw) }))
}
