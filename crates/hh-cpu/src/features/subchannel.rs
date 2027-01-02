// SPDX-License-Identifier: QPL-1.0
// IO.C         (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from io.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that operate a subchannel.

use std::sync::Arc;

use hh_channel::{ChannelMode, Outcome, PathControl, Request, RequestFlags, Response};
use hh_channel::{Subchannel, SubchannelId};

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// The register that contains the name of the subchannel.
pub(super) const SUBCHANNEL: Register = Register::new(1);
/// The condition code if the subchannel does not exist or does not operate.
pub(super) const NOT_OPERATIONAL: u8 = 3;

/// The instructions of the channel subsystem.
#[derive(Clone, Copy, Debug)]
pub struct SubchannelControl;

impl<A: Arch> Feature<A> for SubchannelControl {
    fn name(&self) -> &'static str {
        "subchannel-control"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB230), "CSCH", |cpu, _: S| request(cpu, |device| device.clear()));
        set.add(Two(0xB231), "HSCH", |cpu, _: S| request(cpu, |device| device.halt()));
        set.add(Two(0xB232), "MSCH", modify_subchannel);
        set.add(Two(0xB233), "SSCH", start_subchannel);
        set.add(Two(0xB234), "STSCH", store_subchannel);
        set.add(Two(0xB235), "TSCH", test_subchannel);
        set.add(Two(0xB236), "TPI", test_pending_interruption);
        set.add(Two(0xB237), "SAL", set_address_limit);
        set.add(Two(0xB238), "RSCH", |cpu, _: S| request(cpu, Subchannel::resume));
        set.add(Two(0xB239), "STCRW", store_channel_report);
        set.add(Two(0xB23A), "STCPS", store_channel_path_status);
        set.add(Two(0xB23B), "RCHP", reset_channel_path);
        set.add(Two(0xB23C), "SCHM", set_channel_monitor);
    }
}

/// The instruction `XSCH`.
#[derive(Clone, Copy, Debug)]
pub struct CancelSubchannel;

impl<A: Arch> Feature<A> for CancelSubchannel {
    fn name(&self) -> &'static str {
        "cancel-subchannel"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["subchannel-control"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB276), "XSCH", |cpu, _: S| request(cpu, |device| device.cancel()));
    }
}

/// Returns the subchannel that general register 1 names, or `None` if it does not exist.
///
/// - `cpu`: the CPU.
pub(super) fn named_subchannel<A: Arch>(cpu: &Cpu<A>) -> Result<Option<Arc<Subchannel>>, Trap> {
    let id = SubchannelId::from_word(cpu.register(SUBCHANNEL)).ok_or(ProgramCode::OPERAND)?;
    Ok(cpu.channels().subchannel(id))
}

/// Returns the address of an operand that must start on a word boundary.
///
/// - `cpu`: the CPU.
/// - `op`: the operands.
fn word_operand<A: Arch>(cpu: &Cpu<A>, op: S) -> Result<Location, Trap> {
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 4)?;
    Ok(at)
}

/// Requests a function of the subchannel in general register 1, and sets the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `function`: the function.
fn request<A: Arch>(
    cpu: &mut Cpu<A>,
    function: impl FnOnce(&Arc<Subchannel>) -> Outcome,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let subchannel = named_subchannel(cpu)?;
    cpu.psw.condition =
        subchannel.map_or(NOT_OPERATIONAL, |subchannel| function(&subchannel).condition_code());
    Ok(())
}

/// `MSCH`: changes the path management control word of a subchannel.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the new word.
fn modify_subchannel<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = word_operand(cpu, op)?;
    let mut bytes = [0; PathControl::SIZE];
    cpu.fetch_bytes(at, &mut bytes)?;
    let path = PathControl::from_bytes(&bytes);
    if !path.is_permitted() {
        return Err(ProgramCode::OPERAND.into());
    }
    request(cpu, |subchannel| subchannel.modify(&path))
}

/// `SSCH`: starts a channel program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the operation request block.
fn start_subchannel<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = word_operand(cpu, op)?;
    let mut bytes = [0; Request::SIZE];
    cpu.fetch_bytes(at, &mut bytes)?;
    let block = Request::from_bytes(&bytes);
    let mut not_permitted = RequestFlags::TRANSPORT | RequestFlags::RESERVED;
    if A::CHANNELS != ChannelMode::ZArchitecture {
        not_permitted |= RequestFlags::MODIFIED_ADDRESSES;
    }
    if block.flags.intersects(not_permitted) || block.program & 0x8000_0000 != 0 {
        return Err(ProgramCode::OPERAND.into());
    }
    request(cpu, |subchannel| subchannel.start(&block))
}

/// `STSCH`: stores the path management control word and the status of a subchannel. The status
/// does not change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the operand.
fn store_subchannel<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    const SIZE: usize = 52;
    const STATUS: usize = PathControl::SIZE;
    cpu.require_supervisor()?;
    let Some(subchannel) = named_subchannel(cpu)? else {
        cpu.psw.condition = NOT_OPERATIONAL;
        return Ok(());
    };
    let at = word_operand(cpu, op)?;
    let (path, status) = subchannel.store();
    // The last 12 bytes are for the model. They are zero.
    let mut block = [0; SIZE];
    block[..STATUS].copy_from_slice(&path.to_bytes());
    block[STATUS..STATUS + 12].copy_from_slice(&status.to_bytes());
    cpu.store_bytes(at, &block)?;
    cpu.psw.condition = 0;
    Ok(())
}

/// `TSCH`: stores the status of a subchannel, and clears it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the interruption response block.
fn test_subchannel<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = word_operand(cpu, op)?;
    let subchannel = named_subchannel(cpu)?.filter(|subchannel| subchannel.is_enabled());
    let Some(subchannel) = subchannel else {
        cpu.psw.condition = NOT_OPERATIONAL;
        return Ok(());
    };
    // An exception must occur before the status is lost.
    let span = cpu.span(at, Response::SIZE as u64, Access::Store)?;
    let (outcome, response) = subchannel.test();
    if let Some(response) = response {
        cpu.write_span(span, &response.to_bytes())?;
    }
    cpu.psw.condition = outcome.condition_code();
    Ok(())
}

/// `TPI`: accepts a pending interruption without a change of the PSW.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the interruption code. Address zero selects the prefix area.
fn test_pending_interruption<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = word_operand(cpu, op)?;
    // An exception must occur before the interruption is lost.
    let span = if at.address == 0 { None } else { Some(cpu.span(at, 8, Access::Store)?) };
    let classes: u32 = cpu.control_register(Register::new(6));
    let interruption = cpu.channels().accept_interruption(classes, None);
    if let Some(interruption) = &interruption {
        if let Some(span) = span {
            let identification = u64::from(interruption.subchannel.id().word()) << 32;
            let code = identification | u64::from(interruption.parameter);
            cpu.write_span(span, &code.to_be_bytes())?;
        } else {
            cpu.store_interruption(interruption);
        }
    }
    cpu.psw.condition = interruption.is_some().into();
    Ok(())
}

/// `SAL`: sets the address that divides storage for the limit modes of the subchannels.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the address.
fn set_address_limit<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let limit: u32 = cpu.register(Register::new(1));
    if limit & 0x8000_FFFF != 0 {
        return Err(ProgramCode::OPERAND.into());
    }
    cpu.channels().set_address_limit(limit.into());
    Ok(())
}

/// `STCPS`: stores one bit for each channel path that a channel program uses now.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the 32 bytes.
fn store_channel_path_status<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 32)?;
    let paths = cpu.channels().busy_paths();
    cpu.store_bytes(at, &paths)
}

/// `STCRW`: stores the next word of the channel reports, or zeros if there is none.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of the operand.
fn store_channel_report<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = word_operand(cpu, op)?;
    // An exception must occur before the report is lost.
    let span = cpu.span(at, 4, Access::Store)?;
    let report = cpu.channels().next_report();
    cpu.write_span(span, &report.unwrap_or(0).to_be_bytes())?;
    cpu.psw.condition = report.is_none().into();
    Ok(())
}

/// `RCHP`: ends all functions that use a channel path. A channel report tells the result.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the identifier
///   of the channel path.
fn reset_channel_path<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let identifier: u32 = cpu.register(Register::new(1));
    let identifier = u8::try_from(identifier).map_err(|_| ProgramCode::OPERAND)?;
    cpu.channels().reset_path(identifier);
    cpu.psw.condition = 0;
    cpu.attention = true;
    Ok(())
}

/// `SCHM`: starts or stops the measurement of the channel subsystem.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the options, and
///   general register 2 contains the address of the measurement blocks.
fn set_channel_monitor<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    /// The channel subsystem updates the measurement blocks.
    const UPDATES_BLOCKS: u32 = 2;
    /// The program must not use these options. They include the options for zones.
    const RESERVED: u32 = 0x0FFF_FFFC;
    /// The blocks start on a multiple of this number.
    const ALIGNMENT: u64 = 32;
    cpu.require_supervisor()?;
    let options: u32 = cpu.register(Register::new(1));
    if options & RESERVED != 0 {
        return Err(ProgramCode::OPERAND.into());
    }
    let has_long_addresses = A::CHANNELS == ChannelMode::ZArchitecture;
    let origin = if has_long_addresses {
        cpu.register::<u64>(Register::new(2))
    } else {
        cpu.register::<u32>(Register::new(2)).into()
    };
    let updates_blocks = options & UPDATES_BLOCKS != 0;
    if updates_blocks
        && (!origin.is_multiple_of(ALIGNMENT) || !has_long_addresses && origin >= 1 << 31)
    {
        return Err(ProgramCode::OPERAND.into());
    }
    let key = (options >> 24) as u8;
    cpu.channels().set_measurement(updates_blocks.then_some((origin, key)));
    Ok(())
}
