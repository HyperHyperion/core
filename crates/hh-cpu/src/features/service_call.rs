// SPDX-License-Identifier: QPL-1.0
// SERVICE.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from service.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `SERVC`, which connects the operating system to the service processor.

use hh_processor::system::speed_factors;
use hh_service::characteristic as machine;
use hh_service::{MachineFacts, Outcome, cpu_function};

use crate::access::Access;
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rre;
use crate::instruction_set::{Installer, Opcode};
use crate::program::{ProgramCode, Trap};

/// The size of the header of a control block.
const HEADER: u64 = 8;
/// A control block must be before this address.
const LIMIT: u64 = 0x8000_0000;

/// The instruction `SERVC`.
#[derive(Clone, Copy, Debug)]
pub struct ServiceCall;

impl<A: Arch> Feature<A> for ServiceCall {
    fn name(&self) -> &'static str {
        "service-call"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Opcode::Two(0xB220), "SERVC", service_call);
    }
}

/// `SERVC`: requests a function of the service processor.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the number of the function. `r2` contains the real
///   address of the control block.
fn service_call<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (command, real): (u32, u32) = (cpu.register(op.r1), cpu.register(op.r2));
    cpu.require_alignment(real.into(), HEADER)?;
    let address = cpu.absolute_in_storage(real.into(), Access::Store)?;
    let length = u64::from(cpu.storage.load::<u16>(address)?);
    let end = address + length;
    // The block must not be in the real or the absolute prefix area.
    let is_in = |area: u64| address < area + A::PREFIX_SIZE && end > area;
    if length < HEADER || end > LIMIT || is_in(0) || is_in(cpu.prefix()) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if end > cpu.storage.size() {
        return Err(ProgramCode::ADDRESSING.into());
    }
    for page in (address..end).step_by(0x1000) {
        cpu.storage.keys().record_access(page, A::KEY_BLOCK, true);
    }
    let service = &cpu.system().service;
    let outcome = service.call(&cpu.storage, address as u32, command, &|| describe(cpu))?;
    cpu.psw.condition = match outcome {
        Outcome::Accepted => 0,
        Outcome::Complete => 1,
        Outcome::Busy => 2,
    };
    cpu.attention = true;
    Ok(())
}

/// Describes the machine for the operating system.
///
/// - `cpu`: the CPU that executes the instruction.
fn describe<A: Arch>(cpu: &Cpu<A>) -> MachineFacts {
    /// The characteristics that depend on an instruction.
    const INSTRUCTIONS: [(Opcode, (usize, u8)); 15] = [
        (Opcode::Two(0xB25F), machine::CHANNEL_CHARACTERISTICS),
        (Opcode::Two(0xB254), machine::MOVE_PAGE),
        (Opcode::Two(0xB241), machine::CHECKSUM),
        (Opcode::Two(0xB277), machine::RESUME_PROGRAM),
        (Opcode::One(0xEE), machine::LOCKED_OPERATION),
        (Opcode::Nibble(0xA7, 4), machine::RELATIVE_IMMEDIATE),
        (Opcode::One(0xA8), machine::COMPARE_MOVE_EXTENDED),
        (Opcode::Two(0xB25A), machine::BRANCH_AND_SET_AUTHORITY),
        (Opcode::Two(0xB30A), machine::BINARY_FLOAT),
        (Opcode::Two(0xB996), machine::LOGICAL_COMPUTATION),
        (Opcode::Two(0xB278), machine::EXTENDED_CLOCK),
        (Opcode::Two(0xB2A5), machine::EXTENDED_TRANSLATION),
        (Opcode::Two(0xB91F), machine::LOAD_REVERSED),
        (Opcode::Two(0xB27D), machine::STORE_SYSTEM_INFORMATION),
        // The linkage stack contains the number of the called space.
        (Opcode::Two(0xB218), machine::CALLED_SPACE),
    ];
    /// The characteristics that depend on a facility.
    const FACILITIES: [(u16, (usize, u8)); 2] =
        [(16, machine::EXTENDED_TRANSLATION_2), (9, machine::SENSE_RUNNING)];
    /// The functions of a CPU with the instruction `SIE`.
    const VIRTUAL_MACHINES: [(usize, u8); 6] = [
        cpu_function::ESA390_GUESTS,
        cpu_function::INTERCEPTED_INSTRUCTION,
        cpu_function::STORAGE_KEY_ASSIST,
        cpu_function::GUEST_PROGRAM_EVENTS,
        cpu_function::REAL_STORAGE_KEYS,
        cpu_function::GUEST_WAIT,
    ];

    let system = cpu.system();
    let mut facts = MachineFacts {
        storage: cpu.storage.size(),
        expanded_storage: system.expanded_storage().map_or(0, |storage| storage.blocks() * 0x1000),
        cpus: system.signals.addresses().len() as u16,
        speed_factors: speed_factors(),
        paths: system.channels.path_states(),
        ..MachineFacts::default()
    };
    let instructions = cpu.instructions();
    let with_instruction =
        INSTRUCTIONS.into_iter().filter(|(opcode, _)| instructions.contains(*opcode));
    let with_facility =
        FACILITIES.into_iter().filter(|(number, _)| instructions.has_facility(*number));
    let has_z_architecture = A::NAME == ZArch::NAME || instructions.has_facility(1);
    let others = [
        (system.identity().partition.is_some(), machine::PARTITION),
        (A::HAS_SUPPRESSION_ON_PROTECTION, machine::SUPPRESSION_ON_PROTECTION),
        (has_z_architecture, machine::Z_ARCHITECTURE),
        (has_z_architecture, machine::ENHANCED_SUPPRESSION),
        (true, machine::SPECIAL_CPUS),
    ];
    let others = others.into_iter().filter(|(is_present, _)| *is_present);
    for (byte, bit) in with_instruction
        .map(|(_, bit)| bit)
        .chain(with_facility.map(|(_, bit)| bit))
        .chain(others.map(|(_, bit)| bit))
    {
        facts.characteristics[byte] |= bit;
    }
    for (byte, bit) in
        [cpu_function::PRIVATE_SPACE, cpu_function::FETCH_ONLY, cpu_function::PROGRAM_EVENT_2]
    {
        facts.cpu_functions[byte] |= bit;
    }
    if instructions.contains(Opcode::Two(0xB214)) {
        let s370 = (A::NAME != ZArch::NAME).then_some(cpu_function::S370_GUESTS);
        for (byte, bit) in VIRTUAL_MACHINES.into_iter().chain(s370) {
            facts.cpu_functions[byte] |= bit;
        }
    }
    facts
}
