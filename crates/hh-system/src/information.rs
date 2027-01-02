// SPDX-License-Identifier: QPL-1.0

//! Descriptions of the CPUs and of the commands, for a program that shows them.

use hh_machine::Machine;
use hh_processor::Processor;

/// The state of a CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuInfo {
    /// The address of the CPU.
    pub address: u16,
    /// The name of the architecture, such as `z/Arch`.
    pub architecture: &'static str,
    /// The CPU is not in the stopped state. It can be in a wait state.
    pub is_operating: bool,
    /// The number of instructions since the start of the system.
    pub instructions: u64,
    /// The PSW in its storage format.
    pub psw: Vec<u8>,
}

impl CpuInfo {
    /// Describes all CPUs.
    ///
    /// - `machine`: the machine.
    pub(crate) fn all(machine: &Machine) -> Vec<Self> {
        let signals = &machine.system().signals;
        let describe = |cpu: &dyn Processor| {
            let address = cpu.port().address();
            Self {
                address,
                architecture: cpu.architecture(),
                is_operating: signals.is_operating(address) == Some(true),
                instructions: cpu.instruction_count(),
                psw: cpu.psw(),
            }
        };
        machine.cpus().iter().map(|cpu| describe(&**cpu)).collect()
    }
}

/// The registers of a CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registers {
    /// The general and the control registers have 64 bits, not 32.
    pub are_long: bool,
    /// The general registers.
    pub general: [u64; 16],
    /// The control registers.
    pub control: [u64; 16],
    /// The access registers.
    pub access: [u32; 16],
    /// The floating-point registers.
    pub float: [u64; 16],
    /// The prefix register.
    pub prefix: u64,
}

impl Registers {
    /// Reads the registers.
    ///
    /// - `cpu`: the CPU.
    pub(crate) fn of(cpu: &dyn Processor) -> Self {
        Self {
            are_long: cpu.psw().len() == 16,
            general: std::array::from_fn(|register| cpu.general_register(register)),
            control: std::array::from_fn(|register| cpu.control_register(register)),
            access: std::array::from_fn(|register| cpu.access_register(register)),
            float: std::array::from_fn(|register| cpu.float_register(register)),
            prefix: cpu.absolute_address(0),
        }
    }
}

/// The description of an operator command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandInfo {
    /// The names. The first one is the usual name.
    pub names: &'static [&'static str],
    /// The arguments.
    pub usage: &'static str,
    /// One sentence that tells what the command does.
    pub summary: &'static str,
}
