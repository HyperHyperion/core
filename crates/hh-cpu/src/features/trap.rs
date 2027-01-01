// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// STACK.C      (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esame.c and stack.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The trap instructions, and `RESUME PROGRAM`.
//!
//! A `TRAP` instruction can replace an instruction of a program. It saves the state of the
//! program, and calls a trap program. The trap program uses `RP` to return.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Register;
use crate::format::{E, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::psw::{AddressMode, Psw};
use crate::space::Space;

/// The instructions `TRAP2` and `TRAP4`.
#[derive(Clone, Copy, Debug)]
pub struct TrapProgram;

impl<A: Arch> Feature<A> for TrapProgram {
    fn name(&self) -> &'static str {
        "trap"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0x01FF), "TRAP2", |cpu: &mut Cpu<A>, _op: E| trap(cpu, None));
        set.add(Two(0xB2FF), "TRAP4", |cpu: &mut Cpu<A>, op: S| {
            trap(cpu, Some(cpu.address(op.a2)))
        });
    }
}

/// The instruction `RP`.
#[derive(Clone, Copy, Debug)]
pub struct ResumeProgram;

impl<A: Arch> Feature<A> for ResumeProgram {
    fn name(&self) -> &'static str {
        "resume-program"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB277), "RP", resume_program);
    }
}

/// The number of the word in the dispatchable-unit control table that contains the address
/// of the trap control block.
const CONTROL_BLOCK: usize = 11;
/// The control program permits the trap instructions.
const TRAP_ENABLED: u32 = 1;
/// The bits of a word that contain an address in the home address space.
const HOME_ADDRESS: u32 = 0x7FFF_FFF8;
/// Save the PSW in the format of z/Architecture.
const SAVE_LONG_PSW: u32 = 0x0004_0000;
/// Save 64 bits of each general register.
const SAVE_LONG_REGISTERS: u32 = 0x0002_0000;

/// `TRAP2`, `TRAP4`: saves the state of the program, and branches to the trap program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `operand`: the operand address of `TRAP4`, or `None` for `TRAP2`.
fn trap<A: Arch>(cpu: &mut Cpu<A>, operand: Option<u64>) -> Result<(), Trap> {
    cpu.require_translation()?;
    if !matches!(cpu.psw.space, Psw::PRIMARY_SPACE_MODE | Psw::ACCESS_REGISTER_MODE) {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let word = cpu.dispatchable_unit()?.words[CONTROL_BLOCK];
    if word & TRAP_ENABLED == 0 {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let address = u64::from(word & HOME_ADDRESS);

    // The address mode of the program does not apply to the control block and the save area.
    let use_31_bits = |psw: &mut Psw| psw.set_mode(AddressMode::Bits31);
    let mut block = [0; 24];
    cpu.with_psw(use_31_bits, |cpu| cpu.fetch_array(Space::HOME.at(address), &mut block))?;
    let word = |number: usize| {
        u32::from_be_bytes(*block[4 * number..].first_chunk().expect("the number is a constant"))
    };
    let is_z = A::PSW_SIZE == 16;
    let has_long_psw = is_z && word(0) & SAVE_LONG_PSW != 0;
    let has_long_registers = is_z && word(0) & SAVE_LONG_REGISTERS != 0;
    let is_64_bit = cpu.psw.mode().is_64_bit();
    if is_64_bit && !has_long_psw {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }

    let mut next = cpu.psw;
    if !is_64_bit {
        next.set_mode(AddressMode::Bits31);
    }
    next.space = Psw::PRIMARY_SPACE_MODE;
    next.address = u64::from(word(5) & 0x7FFF_FFFF);
    let trace = cpu.prepare_branch_trace(&next)?;

    let (area, length) = make_save_area(cpu, operand, has_long_psw, has_long_registers);
    let target = Space::HOME.at((word(3) & HOME_ADDRESS).into());
    cpu.with_psw(use_31_bits, |cpu| cpu.store_bytes(target, &area[..length]))?;
    cpu.commit_trace(trace)?;
    cpu.set_address_register(Register::new(15), address);
    cpu.branch_to(next);
    Ok(())
}

/// Returns the contents of the trap save area, and its length.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `operand`: the operand address of `TRAP4`, or `None` for `TRAP2`.
/// - `has_long_psw`: true to save all 16 bytes of the PSW.
/// - `has_long_registers`: true to save 64 bits of each general register.
fn make_save_area<A: Arch>(
    cpu: &Cpu<A>,
    operand: Option<u64>,
    has_long_psw: bool,
    has_long_registers: bool,
) -> ([u8; 160], usize) {
    let mut area = [0; 160];
    let mut set = |offset: usize, bytes: &[u8]| {
        area[offset..offset + bytes.len()].copy_from_slice(bytes);
    };
    let flags = u32::from(cpu.execute_target.is_some()) << 31
        | u32::from(operand.is_some()) << 30
        | u32::from(cpu.length) << 16;
    set(0, &flags.to_be_bytes());
    set(8, &(operand.unwrap_or(0) as u32 & 0x7FFF_FFFF).to_be_bytes());
    set(12, &cpu.access_register(Register::new(15)).to_be_bytes());
    if has_long_psw {
        set(16, &cpu.psw.to_16_bytes());
    } else {
        // The ESA/390 format has this bit in each PSW.
        let mut psw = cpu.psw;
        psw.state |= Psw::EXTENDED_CONTROL;
        set(16, &psw.to_8_bytes());
    }
    let size = if has_long_registers { 8 } else { 4 };
    for number in 0..16 {
        let value: u64 = cpu.register(Register::new(number as u8));
        set(32 + number * size, &value.to_be_bytes()[8 - size..]);
    }
    (area, 32 + 16 * size)
}

/// The parameter list of `RP`. It follows the instruction.
#[derive(Clone, Copy, Debug)]
struct ResumeParameters {
    options: u16,
    /// The offset of the PSW in the operand.
    psw: u16,
    /// The offset of the access register.
    access: u16,
    /// The offset of the general register, or of its low half.
    general: u16,
    /// The offset of the high half of the general register.
    high: u16,
}

impl ResumeParameters {
    /// The PSW has 16 bytes.
    const LONG_PSW: u16 = 4;
    /// Load 64 bits of the general register.
    const LONG_REGISTER: u16 = 2;
    /// The two halves of the general register are not together in storage.
    const DISJOINT: u16 = 1;

    /// Reads the parameter list.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn fetch<A: Arch>(cpu: &mut Cpu<A>) -> Result<Self, Trap> {
        let at = Space::INSTRUCTION.at(cpu.wrap(cpu.instruction_address() + 4));
        let mut half = |number: u64| cpu.fetch::<u16>(cpu.after(at, 2 * number));
        let options = half(0)?;
        let permitted = if A::PSW_SIZE == 16 { 7 } else { 0 };
        if options & !permitted != 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        let is_disjoint = options & 3 == Self::LONG_REGISTER | Self::DISJOINT;
        Ok(Self {
            options,
            psw: half(1)?,
            access: half(2)?,
            general: half(3)?,
            high: if is_disjoint { half(4)? } else { 0 },
        })
    }

    /// Returns true if an option is on.
    ///
    /// - `option`: a constant of this type.
    fn has(self, option: u16) -> bool {
        self.options & option != 0
    }
}

/// `RP`: loads a part of the PSW, an access register and a general register from storage.
/// Thus a program that interrupted a different program can return to it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. Its base register is the register that changes.
fn resume_program<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let parameters = ResumeParameters::fetch(cpu)?;
    let at = cpu.operand(op.a2);
    let place = |cpu: &Cpu<A>, offset: u16| cpu.after(at, offset.into());

    let mut bytes = [0; 16];
    let size = if parameters.has(ResumeParameters::LONG_PSW) { 16 } else { 8 };
    cpu.fetch_bytes(place(cpu, parameters.psw), &mut bytes[..size])?;
    let access: u32 = cpu.fetch(place(cpu, parameters.access))?;
    let general = place(cpu, parameters.general);
    let has_long_register = parameters.has(ResumeParameters::LONG_REGISTER);
    let general: u64 = if has_long_register && !parameters.has(ResumeParameters::DISJOINT) {
        cpu.fetch(general)?
    } else {
        let low: u32 = cpu.fetch(general)?;
        let high: u32 = if has_long_register { cpu.fetch(place(cpu, parameters.high))? } else { 0 };
        u64::from(high) << 32 | u64::from(low)
    };

    let next = resumed_psw(cpu, &bytes[..size])?;
    cpu.trace_branch_and_mode(&next)?;
    let base = op.a2.base;
    cpu.set_access_register(base, access);
    if has_long_register {
        cpu.set_register(base, general);
    } else {
        cpu.set_register(base, general as u32);
    }
    let old = cpu.psw.space;
    cpu.branch_to(next);
    if A::translates(&cpu.psw) { cpu.home_space_event(old) } else { Ok(()) }
}

/// Returns the PSW of the CPU with the fields that `RP` changes.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `bytes`: a PSW of 8 or 16 bytes.
fn resumed_psw<A: Arch>(cpu: &Cpu<A>, bytes: &[u8]) -> Result<Psw, Trap> {
    let mut next = cpu.psw;
    next.space = bytes[2] & 0xC0;
    next.condition = bytes[2] >> 4 & 3;
    next.program_mask = bytes[2] & 0x0F;
    if A::translates(&next) {
        match next.space {
            Psw::HOME_SPACE_MODE => cpu.require_supervisor()?,
            Psw::ACCESS_REGISTER_MODE if !A::has_address_space_function(cpu.control[0]) => {
                return Err(ProgramCode::SPECIAL_OPERATION.into());
            }
            _ => {}
        }
    }

    let mode = match (bytes[3] & 1 != 0, bytes[4] & 0x80 != 0) {
        (true, true) if A::PSW_SIZE == 16 => AddressMode::Bits64,
        (true, _) => return Err(ProgramCode::SPECIFICATION.into()),
        (false, true) => AddressMode::Bits31,
        (false, false) => AddressMode::Bits24,
    };
    next.set_mode(mode);
    next.address = match bytes.last_chunk() {
        Some(address) if bytes.len() == 16 => u64::from_be_bytes(*address),
        _ => u64::from_be_bytes(*bytes.first_chunk().expect("the PSW has 8 bytes")) & 0x7FFF_FFFF,
    };
    if next.address & 1 != 0 || !next.address_fits() {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    Ok(next)
}
