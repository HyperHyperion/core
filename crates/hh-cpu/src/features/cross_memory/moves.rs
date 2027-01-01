// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that move bytes between address spaces, or between blocks with
//! different access keys.

use crate::access::Access;
use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::features::handlers::copy_left_to_right;
use crate::format::{Register, SsD, Sse, Ssf};
use crate::long_operand::{LengthSize, length_register};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::space::{Location, Space};

/// A storage operand and the access key for it.
#[derive(Clone, Copy, Debug)]
struct KeyedOperand {
    at: Location,
    /// The access key, in the high four bits.
    key: u8,
}

/// Moves bytes, with an access key for each operand.
///
/// - `MAXIMUM`: the maximum number of bytes.
/// - `cpu`: the CPU that executes the instruction.
/// - `to`, `from`: the operands.
/// - `length`: the number of bytes. The function does nothing if it is zero.
fn move_keyed<A: Arch, const MAXIMUM: usize>(
    cpu: &mut Cpu<A>,
    to: KeyedOperand,
    from: KeyedOperand,
    length: u64,
) -> Result<(), Trap> {
    if length == 0 {
        return Ok(());
    }
    let mut span = |operand: KeyedOperand, access| {
        cpu.with_psw(|psw| psw.key = operand.key, |cpu| cpu.span(operand.at, length, access))
    };
    let from = span(from, Access::Fetch)?;
    let to = span(to, Access::Store)?;
    copy_left_to_right::<A, MAXIMUM>(cpu, to, from, length)
}

/// Reads the length of an operand from a register. Condition code 3 tells that the length
/// is more than the maximum.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `maximum`: the maximum length.
fn limited_length<A: Arch>(cpu: &Cpu<A>, register: Register, maximum: u64) -> (u64, u8) {
    let length = length_register(cpu, register, LengthSize::AddressMode);
    if length <= maximum { (length, 0) } else { (maximum, 3) }
}

/// Moves bytes between two address spaces. The program gives the key for one operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `to`, `from`: the address spaces.
/// - `is_target`: true if the key is for the first operand, and false if it is for the
///   second operand.
fn move_with_length<A: Arch>(
    cpu: &mut Cpu<A>,
    op: SsD,
    to: Space,
    from: Space,
    is_target: bool,
) -> Result<(), Trap> {
    let (length, condition) = limited_length(cpu, op.r1, 256);
    let given = cpu.register::<u8>(op.r3) & 0xF0;
    cpu.require_key(given)?;
    let (to_key, from_key) = if is_target { (given, cpu.psw.key) } else { (cpu.psw.key, given) };
    let to = KeyedOperand { at: to.at(cpu.address(op.a1)), key: to_key };
    let from = KeyedOperand { at: from.at(cpu.address(op.a2)), key: from_key };
    move_keyed::<A, 256>(cpu, to, from, length)?;
    cpu.psw.condition = condition;
    Ok(())
}

/// Causes an exception if the program cannot use the secondary address space.
///
/// - `cpu`: the CPU that executes the instruction.
fn require_two_spaces<A: Arch>(cpu: &Cpu<A>) -> Result<(), Trap> {
    let has_secondary = cpu.control[0] & Cr0::SECONDARY_SPACE != 0;
    let is_permitted = matches!(cpu.psw.space, Psw::PRIMARY_SPACE_MODE | Psw::SECONDARY_SPACE_MODE);
    if has_secondary && is_permitted {
        return cpu.require_translation();
    }
    Err(ProgramCode::SPECIAL_OPERATION.into())
}

/// `MVCP`: moves bytes from the secondary to the primary address space.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` contains the key for the second operand.
pub(super) fn move_to_primary<A: Arch>(cpu: &mut Cpu<A>, op: SsD) -> Result<(), Trap> {
    require_two_spaces(cpu)?;
    move_with_length(cpu, op, Space::PRIMARY, Space::SECONDARY, false)
}

/// `MVCS`: moves bytes from the primary to the secondary address space.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` contains the key for the first operand.
pub(super) fn move_to_secondary<A: Arch>(cpu: &mut Cpu<A>, op: SsD) -> Result<(), Trap> {
    require_two_spaces(cpu)?;
    move_with_length(cpu, op, Space::SECONDARY, Space::PRIMARY, true)
}

/// `MVCK`: moves bytes with a different access key for the second operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` contains the key.
pub(super) fn move_with_key<A: Arch>(cpu: &mut Cpu<A>, op: SsD) -> Result<(), Trap> {
    move_with_length(cpu, op, op.a1.base.into(), op.a2.base.into(), false)
}

/// Moves bytes for `MVCSK` and `MVCDK`. Register 0 contains the length less one, and
/// register 1 contains the key.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `is_target`: true if the key is for the first operand.
fn move_with_register_key<A: Arch>(cpu: &mut Cpu<A>, op: Sse, is_target: bool) -> Result<(), Trap> {
    let length = u64::from(cpu.register::<u8>(Register::new(0))) + 1;
    let given = cpu.register::<u8>(Register::new(1)) & 0xF0;
    cpu.require_key(given)?;
    let (to_key, from_key) = if is_target { (given, cpu.psw.key) } else { (cpu.psw.key, given) };
    let to = KeyedOperand { at: cpu.operand(op.a1), key: to_key };
    let from = KeyedOperand { at: cpu.operand(op.a2), key: from_key };
    move_keyed::<A, 256>(cpu, to, from, length)
}

/// `MVCSK`: moves bytes with a different access key for the second operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub(super) fn move_with_source_key<A: Arch>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    move_with_register_key(cpu, op, false)
}

/// `MVCDK`: moves bytes with a different access key for the first operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub(super) fn move_with_destination_key<A: Arch>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    move_with_register_key(cpu, op, true)
}

/// The specification of one operand of `MVCOS`, in a halfword of register 0.
#[derive(Clone, Copy, Debug)]
struct Specification(u16);

impl Specification {
    /// Returns the access key. Without a key in the specification, it is the PSW key.
    ///
    /// - `psw`: the PSW.
    fn key(self, psw: &Psw) -> u8 {
        if self.0 & 2 != 0 { (self.0 >> 8) as u8 & 0xF0 } else { psw.key }
    }

    /// Returns the address-space mode that the specification contains.
    fn given_mode(self) -> Option<u8> {
        (self.0 & 1 != 0).then_some(self.0 as u8 & 0xC0)
    }

    /// Returns the address-space mode. Without a mode in the specification, it is the mode
    /// of the PSW.
    ///
    /// - `psw`: the PSW.
    fn mode(self, psw: &Psw) -> u8 {
        self.given_mode().unwrap_or(psw.space)
    }

    /// Returns the address space for a mode.
    ///
    /// - `mode`: the address-space mode.
    /// - `base`: the base register of the operand.
    fn space(mode: u8, base: Register) -> Space {
        match mode {
            Psw::PRIMARY_SPACE_MODE => Space::PRIMARY,
            Psw::SECONDARY_SPACE_MODE => Space::SECONDARY,
            Psw::HOME_SPACE_MODE => Space::HOME,
            _ => Space::of_access_register(base),
        }
    }
}

/// `MVCOS`: moves bytes. Register 0 contains the specification of each operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` contains the length.
pub(super) fn move_with_optional_specifications<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Ssf,
) -> Result<(), Trap> {
    cpu.require_translation()?;
    let control: u32 = cpu.register(Register::new(0));
    let (first, second) = (Specification((control >> 16) as u16), Specification(control as u16));
    let modes = [first.mode(&cpu.psw), second.mode(&cpu.psw)];
    let is_home = first.given_mode() == Some(Psw::HOME_SPACE_MODE);
    let is_secondary = modes.contains(&Psw::SECONDARY_SPACE_MODE);
    if is_home && cpu.psw.has_state(Psw::PROBLEM)
        || is_secondary && cpu.control[0] & Cr0::SECONDARY_SPACE == 0
    {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let (to_key, from_key) = (first.key(&cpu.psw), second.key(&cpu.psw));
    cpu.require_key(to_key)?;
    cpu.require_key(from_key)?;
    let (length, condition) = limited_length(cpu, op.r3, 4096);
    let to = Specification::space(modes[0], op.a1.base).at(cpu.address(op.a1));
    let from = Specification::space(modes[1], op.a2.base).at(cpu.address(op.a2));
    let to = KeyedOperand { at: to, key: to_key };
    let from = KeyedOperand { at: from, key: from_key };
    move_keyed::<A, 4096>(cpu, to, from, length)?;
    cpu.psw.condition = condition;
    Ok(())
}
