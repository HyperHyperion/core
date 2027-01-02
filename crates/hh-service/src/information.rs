// SPDX-License-Identifier: QPL-1.0
// SERVICE.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// SERVICE.H    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from service.c and service.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The description of the machine for the operating system.

use crate::block::{Block, HEADER, Response};

/// The size of an increment of expanded storage, in bytes.
const EXPANDED_INCREMENT: u64 = 1 << 20;
/// The size of a block of expanded storage, in bytes.
const EXPANDED_BLOCK: u64 = 1 << 12;
/// The number of bytes that describe the characteristics of the machine.
pub const CHARACTERISTICS: usize = 6;

/// The bits that describe the characteristics of a machine: the number of the byte, and the
/// bit.
pub mod characteristic {
    /// The operating system is in a logical partition.
    pub const PARTITION: (usize, u8) = (0, 0x80);
    /// Storage does not change if protection prevents a store.
    pub const SUPPRESSION_ON_PROTECTION: (usize, u8) = (0, 0x20);
    /// The machine has the instruction `CHSC`.
    pub const CHANNEL_CHARACTERISTICS: (usize, u8) = (0, 0x08);
    /// All guests can use `MVPG`.
    pub const MOVE_PAGE: (usize, u8) = (0, 0x04);
    /// The linkage stack contains the number of the called space.
    pub const CALLED_SPACE: (usize, u8) = (2, 0x02);
    /// The instruction `CKSM`.
    pub const CHECKSUM: (usize, u8) = (2, 0x01);
    /// The instruction `RP`.
    pub const RESUME_PROGRAM: (usize, u8) = (3, 0x80);
    /// The instruction `PLO`.
    pub const LOCKED_OPERATION: (usize, u8) = (3, 0x40);
    /// The instructions with immediate operands and relative addresses.
    pub const RELATIVE_IMMEDIATE: (usize, u8) = (3, 0x10);
    /// The instructions `CLCLE` and `MVCLE`.
    pub const COMPARE_MOVE_EXTENDED: (usize, u8) = (3, 0x08);
    /// The instruction `BSA`.
    pub const BRANCH_AND_SET_AUTHORITY: (usize, u8) = (3, 0x04);
    /// The binary floating-point instructions.
    pub const BINARY_FLOAT: (usize, u8) = (3, 0x02);
    /// The extended logical computation instructions.
    pub const LOGICAL_COMPUTATION: (usize, u8) = (3, 0x01);
    /// The instructions for the extended clock.
    pub const EXTENDED_CLOCK: (usize, u8) = (4, 0x80);
    /// The extended-translation facility 1.
    pub const EXTENDED_TRANSLATION: (usize, u8) = (4, 0x40);
    /// The instructions that load reversed bytes.
    pub const LOAD_REVERSED: (usize, u8) = (4, 0x20);
    /// The extended-translation facility 2.
    pub const EXTENDED_TRANSLATION_2: (usize, u8) = (4, 0x10);
    /// The instruction `STSI`.
    pub const STORE_SYSTEM_INFORMATION: (usize, u8) = (4, 0x08);
    /// The facility for special types of CPUs.
    pub const SPECIAL_CPUS: (usize, u8) = (4, 0x01);
    /// A CPU can sense if a different CPU runs.
    pub const SENSE_RUNNING: (usize, u8) = (5, 0x08);
    /// After a protection exception, the CPU always tells if the translation tables caused it.
    pub const ENHANCED_SUPPRESSION: (usize, u8) = (5, 0x02);
    /// The machine has z/Architecture.
    pub const Z_ARCHITECTURE: (usize, u8) = (5, 0x01);
}

/// The bits that describe the functions of a CPU: the number of the byte, and the bit.
pub mod cpu_function {
    /// The CPU can execute virtual machines of S/370.
    pub const S370_GUESTS: (usize, u8) = (0, 0x80);
    /// The CPU can execute virtual machines of ESA/390.
    pub const ESA390_GUESTS: (usize, u8) = (0, 0x40);
    /// The state description of a virtual machine contains the instruction that caused an
    /// interception.
    pub const INTERCEPTED_INSTRUCTION: (usize, u8) = (0, 0x08);
    /// The CPU saves the reference and change bits of virtual machines.
    pub const STORAGE_KEY_ASSIST: (usize, u8) = (0, 0x04);
    /// The host program can see the program events of a virtual machine.
    pub const GUEST_PROGRAM_EVENTS: (usize, u8) = (1, 0x20);
    /// A virtual machine can use the real reference and change bits.
    pub const REAL_STORAGE_KEYS: (usize, u8) = (1, 0x04);
    /// The CPU can wait for the timers of a virtual machine.
    pub const GUEST_WAIT: (usize, u8) = (5, 0x40);
    /// The control for private address spaces.
    pub const PRIVATE_SPACE: (usize, u8) = (3, 0x80);
    /// The control that permits only fetches from an access-list entry.
    pub const FETCH_ONLY: (usize, u8) = (3, 0x40);
    /// The second version of program-event recording.
    pub const PROGRAM_EVENT_2: (usize, u8) = (3, 0x01);
}

/// The properties of the machine that the operating system can ask about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineFacts {
    /// The size of main storage, in bytes.
    pub storage: u64,
    /// The size of expanded storage, in bytes.
    pub expanded_storage: u64,
    /// The number of CPUs.
    pub cpus: u16,
    /// The bits of [`characteristic`].
    pub characteristics: [u8; CHARACTERISTICS],
    /// The bits of [`cpu_function`].
    pub cpu_functions: [u8; CPU_FUNCTIONS],
    /// For each number of CPUs from two, the relative speed of each CPU.
    pub speed_factors: Vec<u16>,
    /// The channel paths that exist, those that are not available, and those that are
    /// available: one bit for each path.
    pub paths: [[u8; 32]; 3],
}

/// The number of bytes that describe the functions of a CPU.
const CPU_FUNCTIONS: usize = 12;

/// Describes main storage, the CPUs and the characteristics of the machine.
///
/// - `block`: the control block.
/// - `facts`: the machine.
/// - `load_parameter`: the parameter that the operator gave for the initial program load.
pub(crate) fn describe_machine(
    block: &mut Block,
    facts: &MachineFacts,
    load_parameter: [u8; 8],
) -> Response {
    /// The place of the description of the first CPU.
    const CPUS: usize = HEADER + 120;
    /// The size of the description of one CPU.
    const CPU: usize = 16;
    /// The functions of the service processor: information about channel paths and about the
    /// channel subsystem, the parameter for the program load, a map of expanded storage, and
    /// events.
    const FUNCTIONS: [u8; 8] = [0xC0, 0x04, 0x08, 0x40, 0, 0, 0, 0];
    /// The capacity of one CPU.
    const CAPACITY: u32 = 10_000;
    const MEGABYTE: u64 = 1 << 20;

    let cpus = usize::from(facts.cpus);
    let factors = CPUS + CPU * cpus;
    if block.len() < factors {
        return Response::TOO_SHORT;
    }
    block.put(HEADER, &[0; CPUS - HEADER]);
    let mut put = |offset: usize, bytes: &[u8]| block.put(HEADER + offset, bytes);

    // A machine with a large storage has larger increments, because their number has 16 bits.
    let megabytes = facts.storage / MEGABYTE;
    let increment = facts.storage.div_ceil(u64::from(u16::MAX) * MEGABYTE).max(1);
    let increments = megabytes / increment;
    put(0, &(increments as u16).to_be_bytes());
    match u8::try_from(increment) {
        Ok(increment) => put(2, &[increment]),
        Err(_) => put(92, &(increment as u32).to_be_bytes()),
    }
    // The size of a storage block in units of 1024 bytes, and the interleave interval.
    put(3, &[4]);
    put(4, &1_u16.to_be_bytes());
    let expanded = facts.expanded_storage / EXPANDED_INCREMENT;
    put(24, &(expanded as u32).to_be_bytes());
    put(28, &((EXPANDED_INCREMENT / EXPANDED_BLOCK) as u32).to_be_bytes());

    let count = facts.speed_factors.len().min(cpus.saturating_sub(1));
    let (number, place) = ((count as u16).to_be_bytes(), (factors as u16).to_be_bytes());
    put(8, &facts.cpus.to_be_bytes());
    put(10, &(CPUS as u16).to_be_bytes());
    // There is no information about the area that the hardware uses.
    put(14, &((factors + count * 2) as u16).to_be_bytes());
    put(16, &load_parameter);
    put(40, &FUNCTIONS);
    put(64, &number);
    put(66, &place);
    put(72, &facts.characteristics);
    put(78, &CAPACITY.to_be_bytes());
    let (byte, bit) = characteristic::Z_ARCHITECTURE;
    if facts.characteristics[byte] & bit != 0 {
        put(96, &increments.to_be_bytes());
    }

    for (address, cpu) in (0_u8..).zip((CPUS..factors).step_by(CPU)) {
        block.put(cpu, &[0; CPU]);
        block.put(cpu, &[address]);
        block.put(cpu + 2, &facts.cpu_functions);
    }
    for (place, factor) in (factors..).step_by(2).zip(&facts.speed_factors[..count]) {
        block.put(place, &factor.to_be_bytes());
    }
    Response::INFORMATION
}

/// Describes the channel paths.
///
/// - `block`: the control block.
/// - `paths`: see [`MachineFacts::paths`].
pub(crate) fn describe_paths(block: &mut Block, paths: &[[u8; 32]; 3]) -> Response {
    put_information(block, paths.as_flattened())
}

/// Describes the channel subsystem.
///
/// - `block`: the control block.
pub(crate) fn describe_channels(block: &mut Block) -> Response {
    /// The instruction `XSCH`, and sense data together with the status.
    const FUNCTIONS: u8 = 0x03;
    let mut description = [0; 56];
    description[0] = FUNCTIONS;
    put_information(block, &description)
}

/// Writes information after the header, if the block is large enough.
///
/// - `block`: the control block.
/// - `bytes`: the information.
fn put_information(block: &mut Block, bytes: &[u8]) -> Response {
    if block.len() < HEADER + bytes.len() {
        return Response::TOO_SHORT;
    }
    block.put(HEADER, bytes);
    Response::INFORMATION
}

/// Describes one increment of expanded storage: one bit for each block that is not available.
///
/// - `block`: the control block. It contains the number of the increment. The first is 1.
/// - `size`: the size of expanded storage.
pub(crate) fn describe_expanded_storage(block: &mut Block, size: u64) -> Response {
    const MAP: usize = HEADER + 8;
    const MAP_SIZE: usize = (EXPANDED_INCREMENT / EXPANDED_BLOCK / 8) as usize;
    if block.len() < MAP + MAP_SIZE {
        return Response::TOO_SHORT;
    }
    let increment = u32::from(block.halfword(HEADER)) << 16 | u32::from(block.halfword(HEADER + 2));
    if !(1..=size / EXPANDED_INCREMENT).contains(&increment.into()) {
        return Response::INVALID_RESOURCE;
    }
    block.put(MAP, &[0; MAP_SIZE]);
    Response::INFORMATION
}
