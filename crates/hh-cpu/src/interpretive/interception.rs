// SPDX-License-Identifier: QPL-1.0
// SIE.C        (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2021
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from sie.c and control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The events that stop a virtual machine, and the rules that select them.
//!
//! An instruction in [`RULES`] can need the host program. In the CPU of a virtual machine, a
//! function that applies the rule replaces the function of the instruction. Thus the
//! functions of the instructions do not know about interceptions, and an instruction without
//! a rule is as fast as in a real machine.

use crate::access::Access;
use crate::arch::{Arch, Cr0, ZArch};
use crate::cpu::Cpu;
use crate::format::Instruction;
use crate::instruction_set::{Execute, InstructionSet};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::transaction::Abort;

use super::descriptor::{field, mode};
use super::host::Host;

/// The reason to stop the execution of a virtual machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    /// The host program must do an instruction, or the CPU completed an instruction that the
    /// host program wants to see.
    Instruction {
        /// The CPU completed the instruction.
        is_completed: bool,
    },
    /// The host program must do a program interruption.
    Program {
        /// The instruction does not exist.
        is_operation: bool,
    },
    /// The host program must do an external interruption.
    External,
    /// The virtual machine is in the wait state.
    Wait,
    /// The host program requested that the virtual machine stops.
    StopRequest,
    /// An input/output interruption is possible.
    InputOutputRequest,
    /// An external interruption is possible.
    ExternalRequest,
    /// The host CPU has different work. It then starts the virtual machine again.
    HostWork,
    /// The host must do a program interruption.
    HostException(Trap),
}

/// A bit in the state description with which the host program selects a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Control {
    /// The place of the byte.
    pub offset: u64,
    /// The bit, or the bits.
    pub mask: u8,
}

impl Control {
    /// All operation exceptions cause an interception.
    const OPERATION: Self = Self::interception(0, 0x80);
    /// All privileged-operation exceptions cause an interception.
    const PRIVILEGED: Self = Self::interception(0, 0x40);
    /// All program interruptions cause an interception.
    const ALL_EXCEPTIONS: Self = Self::interception(0, 0x20);
    /// The virtual machine does its external interruptions without an interception.
    pub const EXTERNAL_ASSIST: Self = Self::function(0, 0x80);
    /// The CPU waits for a timer of the virtual machine without an interception.
    pub const WAIT_ASSIST: Self = Self::function(0, 0x20);
    /// The CPU does `MVPG`.
    const MOVE_PAGE: Self = Self::function(0, 0x01);
    /// The virtual machine can use the vector registers.
    pub const VECTOR: Self = Self::function(1, 0x02);
    /// The virtual machine does the protection exceptions that it causes.
    const OWN_PROTECTION: Self = Self::function(2, 0x20);
    /// The CPU does the instructions for transactions.
    const TRANSACTIONS: Self = Self { offset: field::EXTENSIONS, mask: 0x10 };
    /// The CPU tells the virtual machine if its topology changed.
    const TOPOLOGY: Self = Self { offset: field::EXTENSIONS, mask: 0x01 };
    /// The host does an interruption if the virtual machine stores in a page that the
    /// translation tables of the host protect.
    pub const HOST_PROTECTION: Self = Self { offset: field::EXTENSIONS, mask: 0x02 };

    /// Returns a bit that selects an interception.
    ///
    /// - `byte`: the number of the byte.
    /// - `mask`: the bit.
    const fn interception(byte: u64, mask: u8) -> Self {
        Self { offset: field::INTERCEPTIONS + byte, mask }
    }

    /// Returns a bit that selects a function.
    ///
    /// - `byte`: the number of the byte.
    /// - `mask`: the bit.
    const fn function(byte: u64, mask: u8) -> Self {
        Self { offset: field::FUNCTIONS + byte, mask }
    }
}

/// Tells when an instruction causes an interception.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Rule {
    /// The host program always does the instruction.
    Always,
    /// The host program does the instruction if the bit is on.
    If(Control),
    /// The host program does the instruction if the bit is off.
    Unless(Control),
    /// As [`Rule::If`]. Also, the host program does the instruction if the host has no frame
    /// for the operand.
    Probe(Control),
    /// The host program does the instruction if the bit is on. If not, only one CPU of the
    /// virtual machine, or its host program, does such an instruction at a time.
    Exclusive(Control),
    /// The bit selects an interception after the instruction, if the condition code is 1.
    Unequal(Control),
    /// A mask selects the control registers.
    LoadControl,
    /// The host program selects the numbers of the supervisor calls.
    SupervisorCall,
    /// The host program can supply a facility list.
    FacilityList,
    /// The host program does the instruction, but not the question about a change of the
    /// topology.
    Topology,
}

/// The instructions that have a rule.
#[derive(Debug)]
struct RuleGroup {
    rule: Rule,
    /// A program in the problem state cannot use the instructions.
    is_privileged: bool,
    mnemonics: &'static [&'static str],
}

/// Makes a [`RuleGroup`] for privileged instructions.
///
/// - `rule`: the rule.
/// - `mnemonics`: the names of the instructions.
const fn privileged(rule: Rule, mnemonics: &'static [&'static str]) -> RuleGroup {
    RuleGroup { rule, is_privileged: true, mnemonics }
}

/// Makes a [`RuleGroup`] for other instructions.
///
/// - `rule`: the rule.
/// - `mnemonics`: the names of the instructions.
const fn general(rule: Rule, mnemonics: &'static [&'static str]) -> RuleGroup {
    RuleGroup { rule, is_privileged: false, mnemonics }
}

/// Returns the rule for a bit that selects an interception.
///
/// - `byte`: the number of the byte.
/// - `mask`: the bit.
const fn if_on(byte: u64, mask: u8) -> Rule {
    Rule::If(Control::interception(byte, mask))
}

/// The rules. An instruction that is not in the list never causes an interception.
const RULES: &[RuleGroup] = &[
    // The state of the machine and of its CPUs.
    privileged(
        Rule::Always,
        &[
            "SCK", "SPX", "STPX", "STAP", "STIDP", "SIGP", "STSI", "DIAG", "STFL", "TB", "SERVC",
            "LKPG", "PFMF", "RRBM", "IRBM", "PGIN", "PGOUT", "IESBE", "SIE",
        ],
    ),
    // Input and output.
    privileged(
        Rule::Always,
        &[
            "CSCH", "HSCH", "MSCH", "SSCH", "STSCH", "TSCH", "TPI", "SAL", "RSCH", "STCRW",
            "STCPS", "RCHP", "SCHM", "XSCH", "CHSC", "SIGA", "SQBS", "EQBS", "SVS", "SIO", "TIO",
            "HIO", "TCH", "STIDC", "CONCS", "DISCS",
        ],
    ),
    general(Rule::Always, &["PTFF"]),
    general(Rule::FacilityList, &["STFLE"]),
    privileged(Rule::Topology, &["PTF"]),
    general(Rule::Unequal(Control::interception(0, 0x08)), &["TS"]),
    general(Rule::Unequal(Control::interception(0, 0x04)), &["CS", "CSY", "CSG"]),
    general(Rule::Unequal(Control::interception(0, 0x02)), &["CDS", "CDSY", "CDSG"]),
    privileged(Rule::Exclusive(Control::interception(0, 0x01)), &["IPTE", "IDTE", "CSP", "CSPG"]),
    privileged(if_on(1, 0x40), &["LPSW", "LPSWE", "LPSWEY"]),
    general(if_on(1, 0x40), &["EPSW"]),
    privileged(if_on(1, 0x20), &["PTLB", "PALB"]),
    privileged(if_on(1, 0x10), &["SSM"]),
    general(if_on(1, 0x08), &["BSA"]),
    privileged(if_on(1, 0x04), &["STCTL", "STCTG"]),
    privileged(if_on(1, 0x02), &["STNSM"]),
    privileged(if_on(1, 0x01), &["STOSM"]),
    general(if_on(2, 0x80), &["STCK", "STCKF", "STCKE"]),
    privileged(if_on(2, 0x40), &["ISKE", "ISK"]),
    general(if_on(2, 0x40), &["IVSK"]),
    privileged(if_on(2, 0x20), &["SSKE", "SSK"]),
    privileged(if_on(2, 0x10), &["RRBE", "RRB"]),
    general(if_on(2, 0x08), &["PC"]),
    general(if_on(2, 0x04), &["PT", "PTI"]),
    privileged(Rule::Probe(Control::interception(2, 0x02)), &["TPROT"]),
    privileged(if_on(2, 0x01), &["LASP"]),
    privileged(if_on(3, 0x40), &["SPT", "STPT"]),
    general(if_on(3, 0x40), &["ECTG"]),
    privileged(if_on(3, 0x20), &["SCKC", "STCKC"]),
    general(if_on(3, 0x08), &["PR"]),
    general(if_on(3, 0x04), &["BAKR"]),
    privileged(Rule::LoadControl, &["LCTL", "LCTLG"]),
    general(Rule::SupervisorCall, &["SVC"]),
    general(Rule::Unless(Control::TRANSACTIONS), &["TBEGIN", "TBEGINC", "TEND", "TABORT"]),
    privileged(Rule::Unless(Control::TRANSACTIONS), &["ETND"]),
    general(Rule::Unless(Control::MOVE_PAGE), &["MVPG"]),
];

/// An instruction that has a rule.
#[derive(Clone, Copy)]
pub(crate) struct Guarded<A: Arch> {
    rule: Rule,
    is_privileged: bool,
    /// The function of the instruction.
    execute: Execute<A>,
}

/// Adds the rules to the instructions of a virtual machine.
///
/// - `instructions`: the instructions of the features that are on.
pub(super) fn add_rules<A: Arch>(instructions: &mut InstructionSet<A>) {
    for RuleGroup { rule, is_privileged, mnemonics } in RULES {
        for mnemonic in *mnemonics {
            instructions.guard(mnemonic, guarded::<A>, |execute| Guarded {
                rule: *rule,
                is_privileged: *is_privileged,
                execute,
            });
        }
    }
}

/// Applies the rule of an instruction, and executes the instruction if the rule permits it.
///
/// - `cpu`: the CPU of the virtual machine.
/// - `instruction`: the bytes of the instruction.
fn guarded<A: Arch>(cpu: &mut Cpu<A>, instruction: Instruction) -> Result<(), Trap> {
    let Guarded { rule, is_privileged, execute } = cpu.instructions().guarded(instruction);
    if is_privileged {
        cpu.require_supervisor()?;
    }
    let host = cpu.host.as_deref().expect("only a virtual machine has rules");
    let is_intercepted = match rule {
        Rule::Always => true,
        Rule::If(control) | Rule::Probe(control) | Rule::Exclusive(control) => host.has(control),
        Rule::Unless(control) => !host.has(control),
        Rule::Unequal(_) => false,
        Rule::LoadControl => host.watches_controls(instruction),
        Rule::SupervisorCall => host.watches_call(instruction.byte(1)),
        Rule::FacilityList => {
            host.has(Control::interception(0, 0x10)) || host.descriptor.facility_list().is_none()
        }
        Rule::Topology => return perform_topology_function(cpu, instruction),
    };
    if is_intercepted {
        return Err(host.leave(Leave::Instruction { is_completed: false }));
    }
    match rule {
        Rule::Exclusive(_) => execute_alone(cpu, instruction, execute),
        Rule::Unequal(control) => {
            execute(cpu, instruction)?;
            match cpu.host.as_deref() {
                Some(host) if cpu.psw.condition == 1 && host.has(control) => {
                    Err(host.leave(Leave::Instruction { is_completed: true }))
                }
                _ => Ok(()),
            }
        }
        Rule::Probe(_) => {
            let result = execute(cpu, instruction);
            if let Some(host) = cpu.host.as_deref()
                && matches!(host.reason(), Some(Leave::HostException(_)))
            {
                return Err(host.leave(Leave::Instruction { is_completed: false }));
            }
            result
        }
        _ => execute(cpu, instruction),
    }
}

/// Executes an instruction that changes the translation tables while no other CPU of the
/// virtual machine does such an instruction.
///
/// - `cpu`: the CPU of the virtual machine.
/// - `instruction`: the bytes of the instruction.
/// - `execute`: the function of the instruction.
fn execute_alone<A: Arch>(
    cpu: &mut Cpu<A>,
    instruction: Instruction,
    execute: Execute<A>,
) -> Result<(), Trap> {
    /// The first byte of the system control area contains the lock.
    const LOCKED: u8 = 0x80;
    let host = cpu.host.as_deref().expect("only a virtual machine has rules");
    let Some(lock) = host.descriptor.control_area() else { return execute(cpu, instruction) };
    let old = cpu.storage.update(lock, |byte| byte | LOCKED)?;
    if old & LOCKED != 0 {
        // The host program then does the instruction after the other CPU is ready.
        return Err(host.leave(Leave::Instruction { is_completed: false }));
    }
    let result = execute(cpu, instruction);
    cpu.storage.update(lock, |byte| byte & !LOCKED)?;
    result
}

/// Does the function of `PTF` that tells if the topology of the virtual machine changed. The
/// system control area contains a bit for this. The host program does the other functions.
///
/// - `cpu`: the CPU of the virtual machine.
/// - `instruction`: the bytes of the instruction. The first register contains the function.
fn perform_topology_function<A: Arch>(
    cpu: &mut Cpu<A>,
    instruction: Instruction,
) -> Result<(), Trap> {
    /// The number of the function.
    const HAS_CHANGED: u64 = 2;
    /// The place of the bit in the system control area.
    const CHANGE: (u64, u8) = (0x38, 0x80);
    let host = cpu.host.as_deref().expect("only a virtual machine has rules");
    let function = cpu.general[usize::from(instruction.byte(3) >> 4)];
    match host.descriptor.control_area() {
        Some(area) if host.has(Control::TOPOLOGY) && function == HAS_CHANGED => {
            let (place, bit) = CHANGE;
            let old = cpu.storage.update(area + place, |byte| byte & !bit)?;
            cpu.psw.condition = u8::from(old & bit != 0);
            Ok(())
        }
        _ => Err(host.leave(Leave::Instruction { is_completed: false })),
    }
}

impl Host {
    /// Returns true if the host program does a supervisor call.
    ///
    /// - `number`: the number of the call.
    fn watches_call(&self, number: u8) -> bool {
        /// All calls.
        const ALL: u8 = 0x80;
        let [selected, numbers @ ..] =
            self.descriptor.load::<u32>(field::SUPERVISOR_CALLS).to_be_bytes();
        // Each of the next bits is for one of the three numbers.
        selected & ALL != 0
            || (0..3).any(|index| selected & 0x40 >> index != 0 && numbers[index] == number)
    }

    /// Returns true if the host program does a load of control registers.
    ///
    /// - `instruction`: the instruction. Byte 1 contains the first and the last register.
    fn watches_controls(&self, instruction: Instruction) -> bool {
        let registers = instruction.byte(1);
        let (first, last) = (registers >> 4, registers & 15);
        let mask: u16 = self.descriptor.load(field::LOADED_CONTROLS);
        (0..=last.wrapping_sub(first) & 15)
            .any(|index| mask & 0x8000 >> (first.wrapping_add(index) & 15) != 0)
    }
}

impl<A: Arch> Cpu<A> {
    /// Returns the facility list that the program sees.
    pub(crate) fn visible_facilities(&self) -> [u64; 4] {
        /// Facility 1: the machine has z/Architecture.
        const HAS_Z_ARCHITECTURE: u64 = 1 << 62;
        /// Facility 2: the CPU is in z/Architecture.
        const IS_Z_ARCHITECTURE: u64 = 1 << 61;
        let mut list = *self.instructions().facilities();
        let Some(mask) = self.host.as_deref().and_then(|host| host.descriptor.facility_list())
        else {
            return list;
        };
        for (place, part) in (mask..).step_by(8).zip(&mut list) {
            // The host examined the address of the first part.
            *part &= self.storage.load::<u64>(place).unwrap_or(0);
        }
        list[0] |= HAS_Z_ARCHITECTURE;
        if A::NAME == ZArch::NAME {
            list[0] |= IS_Z_ARCHITECTURE;
        } else {
            list[0] &= !IS_Z_ARCHITECTURE;
        }
        list
    }

    /// Requests that the CPU stops the execution of the virtual machine before the next
    /// instruction.
    ///
    /// - `reason`: the reason.
    pub(crate) fn leave_virtual_machine(&mut self, reason: Leave) {
        if let Some(host) = &self.host {
            host.leave(reason);
        }
        self.attention = true;
    }

    /// Completes an instruction that stopped the execution of the virtual machine.
    pub(crate) fn complete_leave(&mut self) {
        self.execute_target = None;
        self.attention = true;
        let Some(host) = self.host.as_deref() else { return };
        let reason = host.reason();
        let is_for_host = matches!(reason, Some(Leave::HostException(_) | Leave::HostWork));
        if self.transaction.is_active() {
            // The program continues after the start of its transaction.
            if !is_for_host {
                host.leave(Leave::HostWork);
            }
            self.abort_between_instructions(Abort::OTHER);
        } else if is_for_host {
            self.repeat_instruction();
        }
    }

    /// Returns true if a program interruption causes an interception. It also selects the
    /// place for the data about the interruption.
    ///
    /// - `trap`: the exception, or code 0 for only a program event.
    /// - `event`: the bit for a program event, or 0.
    pub(crate) fn intercepts_program(&mut self, trap: Trap, event: u16) -> bool {
        /// The data-exception codes for registers that control register 0 does not permit.
        const REGISTER_EXCEPTIONS: [u8; 3] = [0x01, 0x02, Trap::VECTOR.data];
        let Some(host) = self.host.as_deref() else { return false };
        let host_data = host.take_exception_data();
        let is_from_host = host_data.is_some();
        let is_selected = match trap.code {
            ProgramCode::ADDRESSING
            | ProgramCode::SPECIFICATION
            | ProgramCode::SPECIAL_OPERATION => true,
            ProgramCode::PROTECTION => is_from_host || !host.has(Control::OWN_PROTECTION),
            ProgramCode::OPERATION => host.has(Control::OPERATION),
            ProgramCode::PRIVILEGED_OPERATION => host.has(Control::PRIVILEGED),
            // The virtual machine permits the registers, but its host does not.
            ProgramCode::DATA => {
                let refused = self.control[0] & !self.permitted_controls;
                REGISTER_EXCEPTIONS.contains(&trap.data)
                    && refused & (Cr0::ALL_FLOAT_REGISTERS | Cr0::VECTOR) != 0
            }
            _ => false,
        };
        let is_intercepted = is_selected
            || trap.code.0 != 0 && host.has(Control::ALL_EXCEPTIONS)
            || event != 0 && host.descriptor.has(field::MODE, mode::PROGRAM_EVENTS);
        // The host program gives an operation exception back to the virtual machine. Thus the
        // data go to the usual place.
        host.set_intercepting(is_intercepted && trap.code != ProgramCode::OPERATION);
        if let Some((address, register)) = host_data {
            self.translation_address = address;
            self.access_identification = register;
        }
        is_intercepted
    }

    /// Returns the host, if the absolute addresses of the CPU are not addresses of main
    /// storage.
    pub(super) fn paging_host(&self) -> Option<&Host> {
        self.host.as_deref().filter(|host| !host.extent.is_preferred)
    }

    /// Returns true if the PSW permits an input/output interruption from one or more channels.
    pub(super) fn permits_input_output(&self) -> bool {
        // In BC mode, each of the first bits is for a channel.
        let mask = if A::stores_interruption_code(&self.psw) { Psw::INPUT_OUTPUT } else { 0xFE };
        self.psw.system_mask & mask != 0
    }
}

/// Examines that the host has a frame for an address, for a function that only needs the
/// storage key.
///
/// - `cpu`: the CPU.
/// - `absolute`: the absolute address.
pub(super) fn require_frame<A: Arch>(cpu: &Cpu<A>, absolute: u64) -> Result<u64, Trap> {
    cpu.locate(absolute, Access::Fetch)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::arch::{Esa390, S370};
    use crate::feature::FeatureSet;

    /// Returns the names of all instructions of an architecture.
    fn mnemonics<A: Arch>() -> BTreeSet<&'static str> {
        let set = FeatureSet::<A>::default().build().expect("the usual features fit together");
        set.instructions().map(|(_, mnemonic, _)| mnemonic).collect()
    }

    /// A rule with an incorrect name has no effect.
    #[test]
    fn each_rule_has_an_instruction() {
        let mut all = mnemonics::<ZArch>();
        all.extend(mnemonics::<Esa390>());
        all.extend(mnemonics::<S370>());
        let mut seen = BTreeSet::new();
        for mnemonic in RULES.iter().flat_map(|group| group.mnemonics) {
            assert!(all.contains(mnemonic), "{mnemonic} does not exist");
            assert!(seen.insert(mnemonic), "{mnemonic} has two rules");
        }
    }
}
