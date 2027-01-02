// SPDX-License-Identifier: QPL-1.0
// CHSC.C       (C) Copyright Jan Jaeger, 2002-2012
// CHSC.H       (C) Copyright Jan Jaeger, 1999-2012
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from chsc.c, chsc.h and qeth.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instruction with which the program asks the channel subsystem about the configuration.

use hh_channel::{Indicators, PathFlags, Subchannel, SubchannelId};

use super::queued_io::{QUEUE_BUFFER_STATE, THIN_INTERRUPTION, token_of};
use super::system_information::Block;
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rre;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};

/// The size of the page that contains the request and the response.
const PAGE: usize = 0x1000;
/// The size of the smallest request.
const SMALLEST_REQUEST: usize = 0x10;
/// The size of the response without its data.
const HEADER: usize = 8;

/// The instruction `CHANNEL SUBSYSTEM CALL`.
#[derive(Clone, Copy, Debug)]
pub struct ChannelSubsystemCall;

impl<A: Arch> Feature<A> for ChannelSubsystemCall {
    fn name(&self) -> &'static str {
        "channel-subsystem-call"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["subchannel-control"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB25F), "CHSC", channel_subsystem_call);
    }
}

/// The reason why a request has no result. The program gets this number.
#[derive(Clone, Copy, Debug)]
enum Failure {
    /// The channel subsystem does not have this request.
    UnknownRequest = 2,
    /// A field of the request is not correct.
    IncorrectRequest = 3,
}

/// A request of the program.
struct Request(Vec<u8>);

impl Request {
    /// Returns two bytes.
    ///
    /// - `at`: the position of the first byte. The request must contain both bytes.
    fn half(&self, at: usize) -> u16 {
        u16::from_be_bytes([self.0[at], self.0[at + 1]])
    }

    /// Returns eight bytes.
    ///
    /// - `at`: the position of the first byte. The request must contain all bytes.
    fn doubleword(&self, at: usize) -> u64 {
        let [high, low] = [at, at + 4].map(|at| u64::from(self.word(at)));
        high << 32 | low
    }

    /// Returns four bytes.
    ///
    /// - `at`: the position of the first byte. The request must contain all bytes.
    fn word(&self, at: usize) -> u32 {
        u32::from(self.half(at)) << 16 | u32::from(self.half(at + 2))
    }

    /// Makes the answer to a request about consecutive objects. The answer has one entry for
    /// each object. If the page has no space for all entries, the last ones are missing.
    ///
    /// - `first`: the number of the first object.
    /// - `last`: the number of the last object.
    /// - `size`: the size of an entry.
    /// - `describe`: writes an entry. It gets the number of the object and an entry with zeros.
    fn entries(
        &self,
        first: u16,
        last: u16,
        size: usize,
        mut describe: impl FnMut(u16, &mut Block),
    ) -> Result<Vec<u8>, Failure> {
        let space = PAGE.saturating_sub(self.0.len() + HEADER) / size;
        if space == 0 || last < first {
            return Err(Failure::IncorrectRequest);
        }
        let mut entries = Vec::new();
        for number in (first..=last).take(space) {
            let mut entry = Block(vec![0; size]);
            describe(number, &mut entry);
            entries.append(&mut entry.0);
        }
        Ok(entries)
    }

    /// Makes the answer to a request about consecutive subchannels. An entry has 32 bytes.
    ///
    /// - `cpu`: the CPU.
    /// - `set`: the subchannel set.
    /// - `describe`: describes a subchannel that exists.
    fn subchannels<A: Arch>(
        &self,
        cpu: &Cpu<A>,
        set: u16,
        describe: impl Fn(&Subchannel, &mut Block),
    ) -> Result<Vec<u8>, Failure> {
        self.entries(self.half(0x06), self.half(0x0A), 0x20, |number, entry| {
            let id = SubchannelId { set: (set & 3) as u8, number };
            if let Some(subchannel) = cpu.channels().subchannel(id) {
                describe(&subchannel, entry);
            }
        })
    }
}

/// `CHSC`: does a request for the channel subsystem.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the register with the address of a page. It contains the request. The instruction
///   stores the response after the request.
fn channel_subsystem_call<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    /// The response contains the data.
    const SUCCESS: u16 = 1;
    cpu.require_supervisor()?;
    let at = cpu.register_operand(op.r1);
    cpu.require_alignment(at.address, PAGE as u64)?;
    let length = usize::from(cpu.fetch::<u16>(at)?);
    if !(SMALLEST_REQUEST..=PAGE - HEADER).contains(&length) {
        return Err(ProgramCode::OPERAND.into());
    }
    let mut request = Request(vec![0; length]);
    let source = cpu.span(at, length as u64, Access::Fetch)?;
    cpu.read_span(source, &mut request.0)?;
    let target = cpu.span(cpu.after(at, length as u64), (PAGE - length) as u64, Access::Store)?;

    let (code, data) = match answer(cpu, &request) {
        Ok(data) => (SUCCESS, data),
        Err(failure) => (failure as u16, Vec::new()),
    };
    let size = (HEADER + data.len()) as u16;
    let header = [size.to_be_bytes(), code.to_be_bytes(), [0; 2], [0; 2]];
    cpu.write_span(target, &[header.as_flattened(), &data].concat())?;
    cpu.psw.condition = 0;
    Ok(())
}

/// Does a request, and returns the data of the response.
///
/// - `cpu`: the CPU.
/// - `request`: the request.
fn answer<A: Arch>(cpu: &Cpu<A>, request: &Request) -> Result<Vec<u8>, Failure> {
    match request.half(0x02) {
        0x0002 => describe_channel_paths(cpu, request),
        0x0004 => request.subchannels(cpu, request.half(0x04) >> 4, describe_subchannel),
        0x0006 => request.subchannels(cpu, request.half(0x04), describe_control_units),
        0x0010 => describe_channel_subsystem(cpu, request),
        0x0012 => describe_configuration(cpu, request),
        0x0021 if cpu.instructions().has_feature(THIN_INTERRUPTION) => set_indicators(cpu, request),
        0x0024 => request.subchannels(cpu, request.half(0x04) >> 4, |subchannel, entry| {
            describe_queues(cpu, subchannel, entry);
        }),
        _ => Err(Failure::UnknownRequest),
    }
}

/// Describes consecutive channel paths.
///
/// - `cpu`: the CPU.
/// - `request`: the request. Byte 7 is the identifier of the first channel path, and byte 11 is
///   that of the last one.
fn describe_channel_paths<A: Arch>(cpu: &Cpu<A>, request: &Request) -> Result<Vec<u8>, Failure> {
    /// The program wants the long format.
    const LONG: u8 = 0x10;
    /// The channel path exists.
    const VALID: u8 = 0x80;
    let mut kinds = [None; 0x100];
    for subchannel in cpu.channels().subchannels() {
        if subchannel.is_valid() {
            let (path, _) = subchannel.store();
            let kind = subchannel.channel_path().kind;
            kinds[usize::from(path.path_identifiers[0])].get_or_insert(kind);
        }
    }
    let size = if request.0[0x04] & LONG != 0 { 0x20 } else { 0x08 };
    let [first, last] = [0x07, 0x0B].map(|at| request.0[at].into());
    request.entries(first, last, size, |identifier, entry| {
        entry.put(3, [identifier as u8]);
        if let Some(kind) = kinds[usize::from(identifier)] {
            entry.put(0, [VALID]);
            entry.put(2, [kind]);
        }
    })
}

/// The subchannel exists.
const SUBCHANNEL_VALID: u8 = 0x80;
/// The subchannel has a device.
const DEVICE_VALID: u8 = 0x40;

/// Returns the flags of an entry about a subchannel.
///
/// - `subchannel`: the subchannel.
fn validity(subchannel: &Subchannel) -> u8 {
    SUBCHANNEL_VALID | if subchannel.is_valid() { DEVICE_VALID } else { 0 }
}

/// Describes the connection of a subchannel to the channel paths.
///
/// - `subchannel`: the subchannel.
/// - `entry`: the entry.
fn describe_subchannel(subchannel: &Subchannel, entry: &mut Block) {
    let (path, _) = subchannel.store();
    let link = subchannel.channel_path().link_address;
    let paths_with_link = if link == 0 { 0 } else { path.installed_paths };
    entry.put(0, [validity(subchannel), path.device.to_be_bytes()[1]]);
    entry.put(2, path.device.to_be_bytes());
    entry.put(4, [path.installed_paths, paths_with_link]);
    entry.put(6, subchannel.id().number.to_be_bytes());
    entry.put(8, path.path_identifiers);
    entry.put(0x10, link.to_be_bytes());
}

/// Describes the control units of a subchannel.
///
/// - `subchannel`: the subchannel.
/// - `entry`: the entry.
fn describe_control_units(subchannel: &Subchannel, entry: &mut Block) {
    let (path, _) = subchannel.store();
    entry.put(0, [validity(subchannel), path.installed_paths]);
    entry.put(2, path.device.to_be_bytes());
    entry.put(6, subchannel.id().number.to_be_bytes());
    entry.put(8, path.path_identifiers);
    for (index, identifier) in path.path_identifiers.into_iter().enumerate() {
        if path.installed_paths & 0x80 >> index != 0 {
            let number = (path.device & 0xF0) << 4 | u16::from(identifier);
            entry.put(0x10 + 2 * index, number.to_be_bytes());
        }
    }
}

/// Describes the functions of the channel subsystem.
///
/// - `cpu`: the CPU.
/// - `request`: the request.
fn describe_channel_subsystem<A: Arch>(
    cpu: &Cpu<A>,
    request: &Request,
) -> Result<Vec<u8>, Failure> {
    /// The number of bytes about the functions of `CHSC`, after those about all functions.
    const CALL_SIZE: usize = 0x7F0;
    /// The number of bytes about all functions.
    const GENERAL_SIZE: usize = 0x7F8;
    let has = |name| cpu.instructions().has_feature(name);
    let in_partition = cpu.system().identity().partition.is_some();
    let has_queues = has("queued-direct-io");
    let has_states = has(QUEUE_BUFFER_STATE);
    let has_thin_interruption = has(THIN_INTERRUPTION);
    // The numbers of the bits are from the definitions of Linux.
    let general = [
        (6, has("cancel-subchannel")),
        // Sense data in the interruption response block.
        (7, true),
        // Changes of the configuration.
        (12, true),
        // Partitions that share channel paths.
        (10, in_partition),
        (13, in_partition),
        // Interruptions of adapters, and the assist for queues. Hyperion also has bit 61. But
        // a host program then expects that adapters can interrupt a virtual machine.
        (41, has_queues),
        (58, has_states),
        (66, has_states),
        (67, has_thin_interruption),
    ];
    // The requests 0002, 0006, 0004, 0024 and 0021.
    let call = [(1, true), (2, true), (3, true), (8, has_queues), (107, has_thin_interruption)];
    request.entries(0, 0, GENERAL_SIZE + CALL_SIZE, |_, entry| {
        for (start, bits) in [(0, general.as_slice()), (GENERAL_SIZE, &call)] {
            for (bit, _) in bits.iter().filter(|(_, is_on)| *is_on) {
                entry.0[start + bit / 8] |= 0x80 >> (bit % 8);
            }
        }
    })
}

/// Describes the configuration of the machine: its partition.
///
/// - `cpu`: the CPU.
/// - `request`: the request.
fn describe_configuration<A: Arch>(cpu: &Cpu<A>, request: &Request) -> Result<Vec<u8>, Failure> {
    /// The largest partition number in the short format.
    const SHORT_LAST: u16 = 15;
    let identity = cpu.system().identity();
    let partition = identity.partition.as_ref();
    let is_short = partition.is_none_or(|partition| partition.number <= SHORT_LAST);
    // The size, the position of the mask of the partitions and the position of their names.
    let (size, mask, names) = if is_short { (0x130, 0xAC, 0xB0) } else { (0x8D0, 0xB0, 0xD0) };
    request.entries(0, 0, size, |_, entry| {
        // The program expects this value, but its purpose is not known.
        entry.put(2, [1]);
        if let Some(partition) = partition {
            let number = usize::from(partition.number);
            let position = if is_short { number.saturating_sub(1) } else { number };
            entry.put(3, [number as u8]);
            entry.put(mask + position / 8, [0x80 >> (position % 8)]);
            entry.put_text(names + 8 * number, 8, &partition.name);
        }
    })
}

/// Selects the bytes that a device changes when it causes an interruption for its queues.
///
/// - `cpu`: the CPU.
/// - `request`: the request.
fn set_indicators<A: Arch>(cpu: &Cpu<A>, request: &Request) -> Result<Vec<u8>, Failure> {
    /// The size of the fields that this function uses.
    const SIZE: usize = 0x30;
    if request.0.len() < SIZE || request.half(0x04) != 0 {
        return Err(Failure::IncorrectRequest);
    }
    let (summary, device, keys) =
        (request.doubleword(0x10), request.doubleword(0x18), request.0[0x20]);
    let indicators = Indicators {
        summary,
        summary_key: keys & 0xF0,
        device,
        device_key: keys << 4,
        class: request.0[0x23] & 7,
    };
    let subchannel = SubchannelId::from_word(request.word(0x2C))
        .and_then(|id| cpu.channels().subchannel(id))
        .and_then(|subchannel| subchannel.queues())
        .ok_or(Failure::IncorrectRequest)?;
    subchannel
        .set_indicators(cpu.storage(), (summary != 0 && device != 0).then_some(indicators))
        .map_err(|_| Failure::IncorrectRequest)?;
    Ok(Vec::new())
}

/// Describes the data queues of a subchannel.
///
/// - `cpu`: the CPU.
/// - `subchannel`: the subchannel.
/// - `entry`: the entry.
fn describe_queues<A: Arch>(cpu: &Cpu<A>, subchannel: &Subchannel, entry: &mut Block) {
    /// The device has queues, and the entry is valid.
    const VALID: u8 = 0xC0;
    /// The purpose of this value is not known.
    const UNKNOWN: u8 = 0x80;
    /// The program must signal changes of the input queues and of the output queues.
    const NEEDS_SIGNALS: u8 = 0x60;
    /// The program sees the states of the buffers after an interruption for the output.
    const OUTPUT_SYNCHRONIZES: u8 = 0x04;
    /// The program sees the states of the buffers after an interruption for the queues.
    const THIN_SYNCHRONIZES: u8 = 0x08;
    /// The program can use `SQBS` and `EQBS`.
    const HAS_STATES: u8 = 0x03;
    /// More properties of the adapter, whose purpose is not known.
    const MORE: u16 = 0x6000;
    let (path, _) = subchannel.store();
    if !path.flags.contains(PathFlags::QUEUES) {
        return;
    }
    let mut properties = UNKNOWN | NEEDS_SIGNALS | OUTPUT_SYNCHRONIZES;
    if cpu.instructions().has_feature(THIN_INTERRUPTION) {
        properties |= THIN_SYNCHRONIZES;
    }
    if cpu.instructions().has_feature(QUEUE_BUFFER_STATE) {
        properties |= HAS_STATES;
        entry.put(0x10, token_of(subchannel.id()).to_be_bytes());
    }
    entry.put(0, [VALID]);
    entry.put(2, subchannel.id().number.to_be_bytes());
    entry.put(6, [properties]);
    if let Some(queues) = subchannel.queues() {
        entry.put(9, [queues.inputs]);
        entry.put(0x0B, [queues.outputs]);
    }
    entry.put(0x0E, MORE.to_be_bytes());
}
