// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that a control program uses to operate the CPU.
//!
//! This version does not contain all of them. Each instruction that is missing
//! causes an operation exception.

use super::handlers::{load_control, store_control};
use crate::access::Access;

use hh_processor::system::IdentityFormat;

use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::features::handlers::insert_byte;
use crate::format::{Register, Rre, S, Si, Sse};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::operand::Word;
use crate::program::{ProgramCode, Trap};
use crate::program_event::Cr9;
use crate::psw::Psw;
use crate::space::Space;
use crate::translation::{Fault, Mapping, Place};

/// The instructions that a control program uses to operate the CPU.
#[derive(Clone, Copy, Debug)]
pub struct Control;

impl<A: Arch> Feature<A> for Control {
    fn name(&self) -> &'static str {
        "control"
    }

    fn install(&self, set: &mut Installer<A>) {
        // Control registers and the PSW.
        set.add(One(0xB7), "LCTL", load_control::<A, u32, false>);
        set.add(One(0xB6), "STCTL", store_control::<A, u32, false>);
        set.add(One(0x80), "SSM", set_system_mask);
        set.add(One(0xAC), "STNSM", store_then_and_system_mask);
        set.add(One(0xAD), "STOSM", store_then_or_system_mask);
        set.add(Two(0xB20A), "SPKA", set_psw_key_from_address);
        set.add(Two(0xB20B), "IPK", insert_psw_key);

        // The CPU and its prefix.
        set.add(Two(0xB202), "STIDP", store_cpu_id);
        set.add(Two(0xB212), "STAP", store_cpu_address);
        set.add(Two(0xB210), "SPX", set_prefix);
        set.add(Two(0xB211), "STPX", store_prefix);

        // Storage.
        set.add(Two(0xB20D), "PTLB", purge_translation_lookaside_buffer);
        set.add(Two(0xB22C), "TB", test_block);
        set.add(Two(0xE501), "TPROT", test_protection);
    }
}

/// The instructions that use a real address while address translation is on. S/370
/// does not have them.
#[derive(Clone, Copy, Debug)]
pub struct RealAddressAccess;

impl<A: Arch> Feature<A> for RealAddressAccess {
    fn name(&self) -> &'static str {
        "real-address-access"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB24B), "LURA", load_using_real_address::<A, u32>);
        set.add(Two(0xB246), "STURA", store_using_real_address::<A, u32>);
    }
}

/// `SSM`: replaces the system mask.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_system_mask<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    if cpu.control[0] & Cr0::SSM_SUPPRESSION != 0 {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    let mask = cpu.fetch(cpu.operand(op.a2))?;
    cpu.set_system_mask(mask)
}

/// Stores the system mask, and then changes it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `change`: calculates the new mask from the old mask and the immediate byte.
fn store_then_change<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Si<false>,
    change: impl Fn(u8, u8) -> u8,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let old = cpu.psw.system_mask;
    cpu.store(cpu.operand(op.a1), old)?;
    cpu.set_system_mask(change(old, op.i2))
}

/// `STNSM`: stores the system mask, and then sets bits to zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_then_and_system_mask<A: Arch>(cpu: &mut Cpu<A>, op: Si<false>) -> Result<(), Trap> {
    store_then_change(cpu, op, |mask, byte| mask & byte)
}

/// `STOSM`: stores the system mask, and then sets bits to one.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_then_or_system_mask<A: Arch>(cpu: &mut Cpu<A>, op: Si<false>) -> Result<(), Trap> {
    store_then_change(cpu, op, |mask, byte| mask | byte)
}

/// Causes an exception if the CPU is in the problem state, and the control
/// program did not give the authority.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `authority`: true if the control program gave the authority.
fn require_authority<A: Arch>(cpu: &Cpu<A>, authority: bool) -> Result<(), Trap> {
    if cpu.psw.has_state(Psw::PROBLEM) && !authority {
        return Err(ProgramCode::PRIVILEGED_OPERATION.into());
    }
    Ok(())
}

/// `SPKA`: replaces the PSW key with bits of the operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_psw_key_from_address<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let key = cpu.address(op.a2) as u8 & 0xF0;
    // Control register 3 contains a mask with one bit for each key.
    let keys: u32 = cpu.control_register(Register::new(3));
    require_authority(cpu, keys << (key >> 4) & 0x8000_0000 != 0)?;
    cpu.psw.key = key;
    Ok(())
}

/// `IPK`: inserts the PSW key into register 2.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction does not use the operand.
fn insert_psw_key<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    require_authority(cpu, cpu.control[0] & Cr0::EXTRACTION_AUTHORITY != 0)?;
    let register = Register::new(2);
    let value: u32 = cpu.register(register);
    cpu.set_register(register, insert_byte(value, cpu.psw.key.into()));
    Ok(())
}

/// Stores data about the CPU for a privileged instruction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. Its address must be a multiple of its size.
/// - `value`: the data.
fn store_for_supervisor<A: Arch, M: crate::operand::Operand>(
    cpu: &mut Cpu<A>,
    op: S,
    value: M,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, M::SIZE)?;
    cpu.store(at, value)
}

/// `STIDP`: stores the identification of the CPU.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_cpu_id<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let format = match (A::PSW_SIZE, A::HAS_31_BIT_MODE) {
        (16, _) => IdentityFormat::NoVersion,
        (_, true) => IdentityFormat::Address,
        (_, false) => IdentityFormat::Serial,
    };
    let id = cpu.system().identity().cpu_id(cpu.cpu_address(), format);
    store_for_supervisor(cpu, op, id)
}

/// `STAP`: stores the address of the CPU.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_cpu_address<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    store_for_supervisor(cpu, op, cpu.cpu_address())
}

/// `STPX`: stores the prefix.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_prefix<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    store_for_supervisor(cpu, op, cpu.prefix() as u32)
}

/// `SPX`: replaces the prefix.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_prefix<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 4)?;
    let prefix = u64::from(cpu.fetch::<u32>(at)? & 0x7FFF_FFFF) & !(A::PREFIX_SIZE - 1);
    if prefix + A::PREFIX_SIZE > cpu.storage().size() {
        return Err(ProgramCode::ADDRESSING.into());
    }
    cpu.prefix = prefix;
    cpu.purge_lookaside();
    cpu.purge_access_list();
    Ok(())
}

/// `PTLB`: deletes the saved results of address translation in this CPU.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction does not use the operand.
fn purge_translation_lookaside_buffer<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.purge_lookaside();
    Ok(())
}

/// `TB`: writes zeros to a 4K block, and tells if the program can use the block.
/// The storage of this machine is always correct.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` contains a real address.
fn test_block<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.clear_block(cpu.address_register(op.r2))?;
    cpu.psw.condition = 0;
    cpu.set_address_register(Register::new(0), 0);
    Ok(())
}

/// `TPROT`: tells which accesses to the first operand are permitted with the
/// access key in the second operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn test_protection<A: Arch>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (at, key) = (cpu.operand(op.a1), cpu.address(op.a2) as u8 & 0xF0);
    let mapping = if A::translates(&cpu.psw) {
        match cpu.map(at) {
            Ok(mapping) => mapping,
            Err(Fault { code, place: Place::Error }) => return Err(code.into()),
            Err(_) => {
                cpu.psw.condition = 3;
                return Ok(());
            }
        }
    } else {
        Mapping::of_real(at.address)
    };
    cpu.psw.condition = if !cpu.permits(at.address, &mapping, key, Access::Fetch)? {
        2
    } else if !cpu.permits(at.address, &mapping, key, Access::Store)? {
        1
    } else {
        0
    };
    Ok(())
}

/// `LURA`, `LURAG`: loads a register from a real address.
///
/// - `W`: the type of the operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` contains the address.
pub fn load_using_real_address<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let address = cpu.address_register(op.r2);
    cpu.require_alignment(address, W::SIZE)?;
    let value: W = cpu.fetch(Space::REAL.at(address))?;
    cpu.set_register(op.r1, value);
    Ok(())
}

/// `STURA`, `STURG`: stores a register at a real address.
///
/// - `W`: the type of the operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` contains the address.
pub fn store_using_real_address<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let address = cpu.address_register(op.r2);
    cpu.require_alignment(address, W::SIZE)?;
    cpu.store(Space::REAL.at(address), cpu.register::<W>(op.r1))?;
    cpu.events.record(Cr9::STORE | Cr9::REAL_STORE);
    Ok(())
}
