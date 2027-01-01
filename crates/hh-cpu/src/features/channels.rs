// SPDX-License-Identifier: QPL-1.0
// IO.C         (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from io.c and channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The input/output instructions of S/370. They operate a device with its device number.

use std::sync::Arc;

use hh_channel::{Answer, Request, RequestFlags, Subchannel};
use hh_processor::signals::{Response, status};

use crate::arch::S370;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{S, Si};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::program::Trap;

/// The place of the channel address word in the prefix area.
const CHANNEL_ADDRESS: u64 = 0x48;
/// The place where `STIDC` stores the type of a channel in the prefix area.
const CHANNEL_ID: u64 = 0xA8;
/// The condition code if there is no channel or device.
const NOT_OPERATIONAL: u8 = 3;

/// The instructions for channels and devices.
#[derive(Clone, Copy, Debug)]
pub struct Channels;

impl Feature<S370> for Channels {
    fn name(&self) -> &'static str {
        "channels"
    }

    fn install(&self, set: &mut Installer<S370>) {
        // Byte 1 selects one of two or three instructions with the same operation code.
        set.add(One(0x9C), "SIO", start_io);
        set.add(One(0x9D), "TIO", |cpu, op| operate(cpu, op, |device| device.test_io()));
        set.add(One(0x9E), "HIO", |cpu, op| operate(cpu, op, |device| device.halt_io()));
        set.add(One(0x9F), "TCH", test_channel);
        set.add(Two(0xB203), "STIDC", store_channel_id);
    }
}

/// The instructions that connect a CPU to a channel set.
#[derive(Clone, Copy, Debug)]
pub struct ChannelSetSwitching;

impl Feature<S370> for ChannelSetSwitching {
    fn name(&self) -> &'static str {
        "channel-set-switching"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["channels"]
    }

    fn install(&self, set: &mut Installer<S370>) {
        set.add(Two(0xB200), "CONCS", connect_channel_set);
        set.add(Two(0xB201), "DISCS", disconnect_channel_set);
    }
}

/// Does a function of a device, and sets the condition code. It stores the status of the
/// device if the answer contains one.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low 16 bits of the address are the device number.
/// - `function`: the function.
fn operate(
    cpu: &mut Cpu<S370>,
    op: Si,
    function: impl FnOnce(&Arc<Subchannel>) -> Answer,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let device = cpu.address(op.a1) as u16;
    let subchannel = cpu.channel_set().and_then(|set| cpu.channels().find_device(set, device));
    let answer = subchannel.map_or(Answer::NotOperational, |subchannel| function(&subchannel));
    match answer {
        Answer::Status(status) => cpu.store_channel_status(&status),
        Answer::Stopping => cpu.clear_channel_status(),
        Answer::Accepted | Answer::Busy | Answer::NotOperational => {}
    }
    cpu.psw.condition = answer.condition_code();
    Ok(())
}

/// `SIO`, `SIOF` and `RIO`: start or continue a channel program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `i2` selects the instruction.
fn start_io(cpu: &mut Cpu<S370>, op: Si) -> Result<(), Trap> {
    const FAST_RELEASE: u8 = 1;
    const RESUME: u8 = 2;
    cpu.require_supervisor()?;
    if op.i2 == RESUME {
        return operate(cpu, op, Subchannel::resume_io);
    }
    // The first four bits are the access key. The next bit permits the suspend function.
    let word = cpu.storage().load::<u32>(cpu.prefix() + CHANNEL_ADDRESS)?;
    let flags = RequestFlags(word) & (RequestFlags::KEY | RequestFlags::SUSPEND);
    let request = Request { flags, program: word & 0x00FF_FFFF, ..Request::default() };
    operate(cpu, op, |subchannel| subchannel.start_io(&request, op.i2 != FAST_RELEASE))
}

/// Returns the devices of a channel.
///
/// - `cpu`: the CPU.
/// - `op`: the operands. Bits 16 to 23 of the address are the channel.
fn devices_of_channel(cpu: &Cpu<S370>, op: S) -> (u8, Vec<Arc<Subchannel>>) {
    let channel = (cpu.address(op.a2) >> 8) as u8;
    let set = cpu.channel_set();
    (channel, set.map_or(Vec::new(), |set| cpu.channels().channel(set, channel)))
}

/// `TCH`: examines if a device on a channel has a pending status.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: see [`devices_of_channel`].
fn test_channel(cpu: &mut Cpu<S370>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (_, devices) = devices_of_channel(cpu, op);
    cpu.psw.condition = if devices.is_empty() {
        NOT_OPERATIONAL
    } else {
        devices.iter().any(|device| device.has_status()).into()
    };
    Ok(())
}

/// `STIDC`: stores the type of a channel.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: see [`devices_of_channel`].
fn store_channel_id(cpu: &mut Cpu<S370>, op: S) -> Result<(), Trap> {
    const BYTE_MULTIPLEXER: u32 = 0x1000_0000;
    const BLOCK_MULTIPLEXER: u32 = 0x2000_0000;
    cpu.require_supervisor()?;
    let (channel, devices) = devices_of_channel(cpu, op);
    if devices.is_empty() {
        cpu.psw.condition = NOT_OPERATIONAL;
        return Ok(());
    }
    let id = if channel == 0 { BYTE_MULTIPLEXER } else { BLOCK_MULTIPLEXER };
    cpu.store_in_prefix(CHANNEL_ID, id);
    cpu.psw.condition = 0;
    Ok(())
}

/// `CONCS`: connects this CPU to a channel set.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low 16 bits of the address are the channel set.
fn connect_channel_set(cpu: &mut Cpu<S370>, op: S) -> Result<(), Trap> {
    const IN_USE: u8 = 1;
    cpu.require_supervisor()?;
    let set = cpu.address(op.a2) as u16;
    let (sets, address) = (&cpu.channels().sets, cpu.cpu_address());
    if sets.user(set).is_some_and(|user| cpu.port.sense(user) == Response::NotOperational) {
        sets.disconnect(set);
    }
    cpu.psw.condition = if !sets.exists(set) {
        NOT_OPERATIONAL
    } else if sets.user(set) == Some(address) || sets.connect(address, set) {
        0
    } else {
        IN_USE
    };
    // The channel set can have interruptions.
    cpu.attention = true;
    Ok(())
}

/// `DISCS`: disconnects a channel set from this CPU, or from a stopped CPU.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low 16 bits of the address are the channel set.
fn disconnect_channel_set(cpu: &mut Cpu<S370>, op: S) -> Result<(), Trap> {
    const IN_USE: u8 = 1;
    cpu.require_supervisor()?;
    let set = cpu.address(op.a2) as u16;
    let sets = &cpu.channels().sets;
    if !sets.exists(set) {
        cpu.psw.condition = NOT_OPERATIONAL;
        return Ok(());
    }
    let is_in_use = match sets.user(set) {
        None => false,
        Some(user) if user == cpu.cpu_address() => false,
        Some(user) => match cpu.port.sense(user) {
            Response::Status(bits) => bits & status::STOPPED == 0,
            Response::NotOperational => false,
            Response::Accepted | Response::Busy => true,
        },
    };
    if !is_in_use {
        sets.disconnect(set);
    }
    cpu.psw.condition = if is_in_use { IN_USE } else { 0 };
    Ok(())
}
