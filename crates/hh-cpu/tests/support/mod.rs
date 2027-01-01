// SPDX-License-Identifier: QPL-1.0

//! A machine with one CPU, for tests that run small guest programs.

#![allow(dead_code, reason = "each test file uses a part of this module")]

pub mod device;
pub mod spaces;
#[allow(unused_imports, unused_macros, reason = "not all test files use the macro")]
pub mod tables;
pub mod vector;

use std::sync::{Arc, Mutex};

use hh_channel::ChannelMode;
use hh_cpu::float::FloatControl;
use hh_cpu::format::Register;
use hh_cpu::{Arch, Cpu, FeatureSet};
use hh_processor::system::System;
use hh_processor::{Event, Exit, Observer, Processor};
use hh_storage::MainStorage;

/// The address where each test program starts.
pub const START: u64 = 0x200;
/// A wait-state PSW address that tells the test that the program completed.
pub const DONE: u64 = 0xD0;

/// Records the program interruption codes.
#[derive(Clone, Default)]
pub struct Recorder(Arc<Mutex<Vec<u16>>>);

impl Observer for Recorder {
    fn event(&mut self, event: Event) {
        let Event::ProgramInterruption { code, .. } = event;
        self.0.lock().unwrap().push(code);
    }
}

/// One CPU, usually with 64K of main storage.
pub struct Machine<A: Arch> {
    pub cpu: Cpu<A>,
    pub storage: Arc<MainStorage>,
    recorder: Recorder,
}

impl<A: Arch> Machine<A> {
    /// Makes a machine with the usual features.
    pub fn new() -> Self {
        Self::with_features(&FeatureSet::default())
    }

    /// Makes a machine. The program new PSW is a wait state.
    ///
    /// - `features`: the features of the CPU.
    pub fn with_features(features: &FeatureSet<A>) -> Self {
        Self::with_storage(features, 0x1_0000)
    }

    /// Makes a machine with a different size of main storage.
    ///
    /// - `features`: the features of the CPU.
    /// - `size`: the number of bytes.
    pub fn with_storage(features: &FeatureSet<A>, size: u64) -> Self {
        let storage = Arc::new(MainStorage::new(size).unwrap());
        let mut cpu =
            Cpu::new(Arc::clone(&storage), Arc::default(), Arc::new(features.build().unwrap()));
        let recorder = Recorder::default();
        cpu.observe(Box::new(recorder.clone()));
        let machine = Self { cpu, storage, recorder };
        machine.write(A::PROGRAM.new, &wait_psw::<A>(DONE));
        machine
    }

    /// Writes bytes to absolute storage.
    pub fn write(&self, address: u64, bytes: &[u8]) {
        self.storage.write(address, bytes).unwrap();
    }

    /// Writes bytes, given as hexadecimal digits, to absolute storage.
    pub fn write_hex(&self, address: u64, digits: &str) {
        self.write(address, &hex(digits));
    }

    /// Reads bytes from absolute storage.
    pub fn read(&self, address: u64, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        self.storage.read(address, &mut bytes).unwrap();
        bytes
    }

    /// Runs a program until it enters a wait state. An operation exception after
    /// the program ends it.
    ///
    /// - `program`: the instructions, as hexadecimal digits.
    pub fn run(&mut self, program: &str) -> Exit {
        self.run_with(program, |_| {})
    }

    /// Runs a program as [`Machine::run`] does, but with a different PSW.
    ///
    /// - `program`: the instructions, as hexadecimal digits.
    /// - `change`: changes the PSW that starts the program.
    pub fn run_with(&mut self, program: &str, change: impl FnOnce(&mut [u8])) -> Exit {
        self.write_hex(START, program);
        let mut psw = running_psw::<A>(START);
        change(&mut psw);
        self.write(A::RESTART.new, &psw);
        self.cpu.restart();
        self.cpu.run(100_000)
    }

    /// Returns the low half of a general register.
    pub fn gr(&self, register: usize) -> u32 {
        self.cpu.general_register(register) as u32
    }

    /// Returns the program interruption codes since the last call.
    pub fn take_codes(&self) -> Vec<u16> {
        std::mem::take(&mut self.recorder.0.lock().unwrap())
    }
}

/// Runs one floating-point instruction.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `features`: the features that are off.
/// - `control`: control register 0.
/// - `float_control`: the floating-point-control register.
/// - `registers`: the numbers and the contents of the floating-point registers.
/// - returns: the machine, and the program interruption code or zero.
pub fn run_float<A: Arch>(
    instruction: &str,
    features: &[&str],
    control: u64,
    float_control: u32,
    registers: &[(u8, u64)],
) -> (Machine<A>, u16) {
    let mut set = FeatureSet::<A>::default();
    for name in features {
        set.set(name, false).unwrap();
    }
    let mut machine = Machine::<A>::with_storage(&set, 0x1_0000);
    machine.write_hex(START, instruction);
    machine.write(A::RESTART.new, &running_psw::<A>(START));
    machine.cpu.set_control_register(Register::new(0), control);
    machine.cpu.float_control = FloatControl(float_control);
    for &(number, value) in registers {
        machine.cpu.set_float_register(Register::new(number), value);
    }
    machine.cpu.restart();
    machine.cpu.run(1);
    let code = machine.take_codes().first().copied().unwrap_or(0);
    (machine, code)
}

/// Makes the data that a group of CPUs shares. Its channels have a small storage of their own.
pub fn system() -> Arc<System> {
    let storage = MainStorage::new(hh_storage::PAGE_SIZE).unwrap();
    Arc::new(System::new(Arc::new(storage), ChannelMode::ZArchitecture))
}

/// Changes hexadecimal digits into bytes. It ignores spaces.
pub fn hex(digits: &str) -> Vec<u8> {
    let digits: Vec<u32> =
        digits.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16).unwrap()).collect();
    digits.chunks(2).map(|pair| (pair[0] << 4 | pair[1]) as u8).collect()
}

/// Makes a PSW for the largest address mode of the architecture.
fn psw<A: Arch>(state: u8, address: u64) -> Vec<u8> {
    if A::PSW_SIZE == 16 {
        let mut bytes = vec![0, state, 0, 1, 0x80, 0, 0, 0];
        bytes.extend(address.to_be_bytes());
        return bytes;
    }
    let basic = if A::NAME == "ESA/390" { 0x80 } else { 0 };
    let mut bytes = vec![0, state | 8, 0, 0];
    bytes.extend((address as u32 | basic << 24).to_be_bytes());
    bytes
}

/// Makes a PSW that runs instructions in the supervisor state.
pub fn running_psw<A: Arch>(address: u64) -> Vec<u8> {
    psw::<A>(0, address)
}

/// Makes a PSW that waits with all interruptions off.
pub fn wait_psw<A: Arch>(address: u64) -> Vec<u8> {
    psw::<A>(2, address)
}
