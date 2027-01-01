// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `PROGRAM CALL`.
//!
//! A program call selects an entry point with a number. The CPU uses the linkage table and
//! an entry table to find the address, the address space and the authority of the program.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, S};
use crate::linkage_stack::{EntryKind, NewEntry};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::translation::{Fault, PrimarySpace, SecondTableEntry};

/// A table entry is not valid.
const INVALID: u32 = 0x8000_0000;
/// The low bits of the program-call number select the entry of the entry table.
const ENTRY_INDEX: u32 = 0xFF;

/// The number that selects a program.
#[derive(Clone, Copy, Debug)]
struct CallNumber {
    /// The number.
    value: u32,
    /// The number that an interruption stores.
    identification: u32,
    /// The number has more than 20 bits.
    is_long: bool,
}

impl CallNumber {
    /// Reads the number from the operand address.
    ///
    /// - `address`: the operand address.
    /// - `has_instances`: true if the CPU uses instance numbers.
    fn new(address: u32, has_instances: bool) -> Self {
        // With instance numbers, bit 44 tells if the number also has high bits.
        let is_long = has_instances && address & 0x8_0000 != 0;
        let value = match (has_instances, is_long) {
            (false, _) => address & 0xF_FFFF,
            (_, false) => address & 0x7_FFFF,
            (_, true) => (address & 0xFFF0_0000) >> 1 | address & 0x7_FFFF,
        };
        Self { value, identification: if is_long { address } else { value }, is_long }
    }
}

/// An entry of the entry table. It describes a program.
#[derive(Clone, Copy, Debug)]
struct EntryPoint {
    /// The key mask that permits the call.
    authorization: u16,
    /// The number of the address space, or zero for the current primary space.
    space_number: u16,
    /// The entry of the address space in the ASN second table.
    space_entry: u32,
    /// The address, with bits that tell the address mode.
    address: u64,
    /// The program starts in the problem state.
    is_problem_state: bool,
    /// The number that the CPU gives to the program.
    parameter: u64,
    /// The key mask of the program.
    key_mask: u16,
    /// The options.
    options: u32,
}

impl EntryPoint {
    /// Put the state of the calling program on the linkage stack.
    const STACKING: u32 = 0x8000_0000;
    /// The program uses 64-bit addresses.
    const IS_64_BIT: u32 = 0x4000_0000;
    /// Replace the access key.
    const REPLACE_KEY: u32 = 0x1000_0000;
    /// Replace the key mask, and do not add to it.
    const REPLACE_KEY_MASK: u32 = 0x0800_0000;
    /// Replace the extended authorization index.
    const REPLACE_INDEX: u32 = 0x0400_0000;
    /// Start in the access-register mode.
    const ACCESS_REGISTERS: u32 = 0x0200_0000;
    /// The new primary space is also the secondary space.
    const NEW_SECONDARY: u32 = 0x0100_0000;

    /// Decodes an entry.
    ///
    /// - `words`: the entry. The last four words are zero if the entry is short.
    fn new<A: Arch>(words: [u32; 8]) -> Self {
        let options = words[4];
        let is_long = A::PSW_SIZE == 16;
        let (space, parameter) = if is_long {
            (words[2], u64::from(words[6]) << 32 | u64::from(words[7]))
        } else {
            (words[0], words[2].into())
        };
        let low = u64::from(words[1] & !1);
        let address = if is_long && options & Self::IS_64_BIT != 0 {
            u64::from(words[0]) << 32 | low | 1
        } else {
            low
        };
        Self {
            authorization: (space >> 16) as u16,
            space_number: space as u16,
            space_entry: words[5] & 0x7FFF_FFC0,
            address,
            is_problem_state: words[1] & 1 != 0,
            parameter,
            key_mask: (words[3] >> 16) as u16,
            options,
        }
    }

    /// Returns true if an option is on.
    ///
    /// - `option`: a constant of this type.
    fn has(&self, option: u32) -> bool {
        self.options & option != 0
    }

    /// Returns true if the program uses 64-bit addresses.
    fn is_64_bit(&self) -> bool {
        self.address & 1 != 0
    }

    /// Returns true if the address has no more bits than its address mode.
    fn address_fits<A: Arch>(&self) -> bool {
        let is_31_bit = A::HAS_31_BIT_MODE && self.address & 0x8000_0000 != 0;
        self.is_64_bit() || is_31_bit || self.address <= 0xFF_FFFF
    }
}

/// `PC`: calls a program that the control program selected for a number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. Its address is the number.
pub(super) fn program_call<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let has_instances = cpu.uses_instances();
    let operand = cpu.address(op.a2) as u32;
    let number = CallNumber::new(operand, has_instances);
    cpu.require_translation()?;
    let has_long_entries = A::has_address_space_function(cpu.control[0]);
    let uses_access_registers = cpu.psw.space == Psw::ACCESS_REGISTER_MODE;
    let is_permitted =
        cpu.psw.space == Psw::PRIMARY_SPACE_MODE || uses_access_registers && has_long_entries;
    if !is_permitted {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }

    let entry_table = find_entry_table(cpu, number)?;
    let entry = find_entry(cpu, number, entry_table)?;
    let is_stacking = entry.has(EntryPoint::STACKING);
    let changes_64_bit_mode = entry.is_64_bit() != cpu.psw.mode().is_64_bit();
    if !is_stacking && (uses_access_registers || A::PSW_SIZE == 16 && changes_64_bit_mode) {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    if !entry.address_fits::<A>() {
        return Err(ProgramCode::PC_TRANSLATION_SPECIFICATION.into());
    }
    if (cpu.control[3] >> 16) as u16 & entry.authorization == 0 {
        cpu.require_supervisor()?;
    }
    let space = match entry.space_number {
        0 => None,
        _ => Some(find_space(cpu, &entry)?),
    };

    let mut next = cpu.psw;
    next.set_target::<A>(entry.address);
    let trace = cpu.prepare_call_trace(operand, number.is_long, &next)?;
    if is_stacking {
        call_with_stack(cpu, number, &entry, space.as_ref().map(|(_, entry)| entry))?;
    } else {
        call_with_registers(cpu, &entry);
    }
    cpu.commit_trace(trace)?;
    cpu.branch_and_set_mode(entry.address);
    cpu.psw.state &= !Psw::PROBLEM;
    if entry.is_problem_state {
        cpu.psw.state |= Psw::PROBLEM;
    }
    cpu.control[3] |= u64::from(entry.key_mask) << 16;
    cpu.set_address_register(Register::new(4), entry.parameter);

    // The old primary space is usually the new secondary space.
    let old = cpu.primary_space().space;
    cpu.set_secondary_space(&old, has_instances);
    let Some((primary, _)) = space else { return Ok(()) };
    cpu.set_primary_space(&primary, has_instances);
    if is_stacking && entry.has(EntryPoint::NEW_SECONDARY) {
        cpu.set_secondary_space(&primary.space, has_instances);
    }
    cpu.space_switch_event(&old)
}

/// Returns the designation of the entry table that a program-call number selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `number`: the number.
fn find_entry_table<A: Arch>(cpu: &mut Cpu<A>, number: CallNumber) -> Result<u32, Trap> {
    let designation = cpu.linkage_designation()?;
    let has_two_tables = cpu.uses_instances();
    let value = number.value;
    let (table, last, index) = if has_two_tables {
        (designation & 0x7FFF_FF00, (designation & 0xFF) << 6 | 0x3F, value >> 13)
    } else {
        (designation & 0x7FFF_FF80, (designation & 0x7F) << 5 | 0x1F, value >> 8)
    };
    let invalid =
        if has_two_tables { ProgramCode::LFX_TRANSLATION } else { ProgramCode::LX_TRANSLATION };
    if index > last && (number.is_long || !has_two_tables) {
        return Err(cpu.space_exception(invalid, number.identification));
    }
    // The CPU ignores a carry into bit 0 of each address.
    let entry: u32 = cpu.table_entry(cpu.absolute(((table + index * 4) & !INVALID).into()))?;
    if entry & INVALID != 0 {
        return Err(cpu.space_exception(invalid, number.identification));
    }
    if !has_two_tables {
        return Ok(entry);
    }

    let index = value >> 8 & 0x1F;
    let address = (entry & 0x7FFF_FF00) + index * 8;
    let [entry, sequence] = cpu.table_words(cpu.absolute(address.into()))?;
    if entry & INVALID != 0 {
        return Err(cpu.space_exception(ProgramCode::LSX_TRANSLATION, number.identification));
    }
    // The high half of register 15 tells which use of the table the program expects.
    let expected = (cpu.register::<u64>(Register::new(15)) >> 32) as u32;
    if sequence != 0 && sequence != expected {
        return Err(cpu.space_exception(ProgramCode::LSTE_SEQUENCE, number.identification));
    }
    Ok(entry)
}

/// Reads the entry for a program-call number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `number`: the number.
/// - `designation`: the designation of the entry table.
fn find_entry<A: Arch>(
    cpu: &mut Cpu<A>,
    number: CallNumber,
    designation: u32,
) -> Result<EntryPoint, Trap> {
    let index = number.value & ENTRY_INDEX;
    // The length of the table has units of four entries.
    if index >> 2 > designation & 0x3F {
        return Err(cpu.space_exception(ProgramCode::EX_TRANSLATION, number.identification));
    }
    let table = designation & 0x7FFF_FFC0;
    let absolute = |offset: u32| cpu.absolute((table.wrapping_add(offset) & !INVALID).into());
    let words = if A::has_address_space_function(cpu.control[0]) {
        cpu.table_words(absolute(index * 32))?
    } else {
        let mut words = [0; 8];
        words[..4].copy_from_slice(&cpu.table_words::<4>(absolute(index * 16))?);
        words
    };
    Ok(EntryPoint::new::<A>(words))
}

/// Finds the address space of a program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `entry`: the program.
fn find_space<A: Arch>(
    cpu: &mut Cpu<A>,
    entry: &EntryPoint,
) -> Result<(PrimarySpace, SecondTableEntry), Trap> {
    cpu.require_number_translation()?;
    let number = entry.space_number;
    let find = || -> Result<_, Fault> {
        if !A::has_address_space_function(cpu.control[0]) {
            let space = cpu.translate_space_number(number)?;
            return Ok((cpu.primary_of_entry(number, &space)?, space));
        }
        // The entry already contains the result of the translation.
        let space = cpu.second_table_entry(entry.space_entry, true)?;
        if space.is_invalid() {
            return Err(ProgramCode::ASX_TRANSLATION.into());
        }
        Ok((cpu.primary_of_entry(number, &space)?, space))
    };
    find().map_err(|fault| cpu.space_exception(fault, number.into()))
}

/// Saves the state of the calling program in registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_entry`: the program.
fn call_with_registers<A: Arch>(cpu: &mut Cpu<A>, _entry: &EntryPoint) {
    let state = u64::from(cpu.psw.has_state(Psw::PROBLEM));
    let link = if cpu.psw.mode().is_64_bit() { cpu.psw.address } else { cpu.return_address() };
    cpu.set_address_register(Register::new(14), link | state);
    let authority = cpu.control[3] & 0xFFFF_0000 | cpu.control[4] & 0xFFFF;
    cpu.set_register(Register::new(3), authority as u32);
}

/// Saves the state of the calling program on the linkage stack, and changes the parts of
/// the state that only this type of call can change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `number`: the number of the program.
/// - `entry`: the program.
/// - `space`: the entry of its address space, if the address space changes.
fn call_with_stack<A: Arch>(
    cpu: &mut Cpu<A>,
    number: CallNumber,
    entry: &EntryPoint,
    space: Option<&SecondTableEntry>,
) -> Result<(), Trap> {
    // The called-space identification has a part of a number that is different for each
    // use of the address space.
    let word = if cpu.uses_instances() { 11 } else { 5 };
    let space = space.map_or(0, |space| {
        u64::from(entry.space_number) << 16 | u64::from(space.words[word] as u16)
    });
    let mode = if entry.is_64_bit() { 0x8000_0000 } else { 0 };
    let called = space << 32 | u64::from(number.value | mode);
    A::push_entry(cpu, &NewEntry { kind: EntryKind::Call, psw: cpu.psw, called })?;

    if entry.has(EntryPoint::REPLACE_KEY) {
        cpu.psw.key = (entry.options >> 16) as u8 & 0xF0;
    }
    if entry.has(EntryPoint::REPLACE_KEY_MASK) {
        cpu.control[3] &= !0xFFFF_0000;
    }
    if entry.has(EntryPoint::REPLACE_INDEX) {
        let index = u64::from(entry.options & 0xFFFF) << 16;
        cpu.control[8] = cpu.control[8] & !0xFFFF_0000 | index;
    }
    cpu.psw.space = if entry.has(EntryPoint::ACCESS_REGISTERS) {
        Psw::ACCESS_REGISTER_MODE
    } else {
        Psw::PRIMARY_SPACE_MODE
    };
    Ok(())
}
