// SPDX-License-Identifier: QPL-1.0

//! Tests of the signals between two CPUs.

mod support;

use std::sync::Arc;

use hh_cpu::format::{Register, VectorRegister};
use hh_cpu::vector::Vector;
use hh_cpu::{Arch, Cpu, Esa390, FeatureSet, S370, ZArch};
use hh_processor::signals::SignalGroup;
use hh_processor::{Exit, Processor};
use support::{DONE, Machine, hex, running_psw, wait_psw};

const WAIT: Exit = Exit::Wait { interruptible: false };
/// The address of the second CPU.
const TARGET: u16 = 5;
/// The address of the program for the second CPU.
const LOOP: u64 = 0x800;

/// Two CPUs with one main storage. The first CPU sends the signals.
struct Pair<A: Arch> {
    sender: Machine<A>,
    target: Cpu<A>,
}

impl<A: Arch> Pair<A> {
    /// Makes the two CPUs. The second CPU is stopped.
    fn new() -> Self {
        let features = FeatureSet::default();
        let mut sender = Machine::with_features(&features);
        let instructions = Arc::new(features.build().unwrap());
        let mut target = Cpu::new(Arc::clone(&sender.storage), Arc::default(), instructions);
        let group = Arc::default();
        sender.cpu.connect(SignalGroup::join(&group, 2));
        target.connect(SignalGroup::join(&group, TARGET));
        Self { sender, target }
    }

    /// Sends a signal to a CPU, and returns the condition code and the status.
    ///
    /// - `to`: the address of the CPU.
    /// - `code`: the order code.
    /// - `parameter`: the parameter.
    fn signal_to(&mut self, to: u16, code: u8, parameter: u64) -> (u8, u32) {
        let cpu = &mut self.sender.cpu;
        for (register, value) in [(4, 0), (5, parameter), (6, to.into())] {
            cpu.set_general_register(register, value);
        }
        // The program ends with an operation exception.
        assert_eq!(self.sender.run(&format!("AE46 00{code:02X}")), WAIT);
        assert_eq!(self.sender.take_codes(), [1]);
        let condition = self.sender.read(A::PROGRAM.old + 2, 1)[0] >> 4 & 3;
        (condition, self.sender.gr(4))
    }

    /// Sends a signal to the second CPU. See [`Pair::signal_to`].
    fn signal(&mut self, code: u8, parameter: u64) -> (u8, u32) {
        self.signal_to(TARGET, code, parameter)
    }

    /// Starts an infinite loop on the second CPU.
    fn start_loop(&mut self) {
        // BC 15,*
        self.sender.write_hex(LOOP, "47F0 0800");
        self.sender.write(A::RESTART.new, &running_psw::<A>(LOOP));
        self.target.restart();
        assert_eq!(self.target.run(10), Exit::Budget);
    }
}

#[test]
fn sense_returns_the_state() {
    let mut pair = Pair::<ZArch>::new();
    assert_eq!(pair.signal(0x01, 0), (1, 0x40));
    assert_eq!(pair.signal(0x15, 0), (1, 0x400));
    // External call
    assert_eq!(pair.signal(0x02, 0), (0, 0));
    assert_eq!(pair.signal(0x02, 0), (1, 0x80));
    assert_eq!(pair.signal(0x01, 0), (1, 0xC0));
    pair.start_loop();
    assert_eq!(pair.signal(0x01, 0), (1, 0x80));
    assert_eq!(pair.signal(0x15, 0), (0, 0));
    // The CPU reset deletes the external call.
    assert_eq!(pair.signal(0x0C, 0), (0, 0));
    assert_eq!(pair.target.run(10), Exit::Stopped);
    assert_eq!(pair.signal(0x01, 0), (1, 0x40));
    // A CPU that does not exist, and an order that does not exist
    assert_eq!(pair.signal_to(9, 0x01, 0), (3, 0));
    assert_eq!(pair.signal_to(9, 0x0D, u64::MAX), (3, 0));
    assert_eq!(pair.signal(0xFF, 0), (1, 0x02));
}

#[test]
fn a_program_in_the_problem_state_cannot_send_signals() {
    let mut machine = Machine::<ZArch>::new();
    machine.run_with("AE46 0001", |psw| psw[1] |= 1);
    assert_eq!(machine.take_codes(), [2]);
}

#[test]
fn a_cpu_stops_starts_and_restarts() {
    let mut pair = Pair::<Esa390>::new();
    pair.start_loop();
    assert_eq!(pair.signal(0x05, 0), (0, 0));
    // The CPU did not complete the order.
    assert_eq!(pair.signal(0x01, 0), (2, 0));
    assert_eq!(pair.target.run(10), Exit::Stopped);
    let count = pair.target.instruction_count();
    assert_eq!(pair.target.run(10), Exit::Stopped);
    assert_eq!(pair.target.instruction_count(), count);

    assert_eq!(pair.signal(0x04, 0), (0, 0));
    assert_eq!(pair.target.run(10), Exit::Budget);
    assert_eq!(pair.target.instruction_count(), count + 10);

    pair.signal(0x05, 0);
    pair.target.run(1);
    assert_eq!(pair.signal(0x06, 0), (0, 0));
    pair.sender.write(0, &wait_psw::<Esa390>(DONE));
    assert_eq!(pair.target.run(10), WAIT);
}

#[test]
fn a_start_does_not_change_a_cpu_that_is_not_stopped() {
    let mut pair = Pair::<ZArch>::new();
    pair.start_loop();
    pair.signal(0x04, 0);
    assert_eq!(pair.target.run(10), Exit::Budget);
    // A CPU in the wait state is in the operating state.
    pair.sender.write(0x1A0, &wait_psw::<ZArch>(DONE));
    pair.target.restart();
    pair.signal(0x04, 0);
    assert_eq!(pair.target.run(10), WAIT);
    assert_eq!(pair.signal(0x01, 0), (0, 0));
}

#[test]
fn a_cpu_can_send_an_order_to_itself() {
    let mut pair = Pair::<ZArch>::new();
    pair.sender.cpu.set_general_register(6, 2);
    assert_eq!(pair.sender.run("AE46 0005 0000"), Exit::Stopped);
    // The operation exception occurs after the start.
    assert!(pair.sender.take_codes().is_empty());
    pair.sender.cpu.start();
    assert_eq!(pair.sender.cpu.run(10), WAIT);
    assert_eq!(pair.sender.take_codes(), [1]);
}

#[test]
fn signals_cause_external_interruptions_with_the_sender() {
    let mut pair = Pair::<ZArch>::new();
    pair.sender.write(0x1B0, &wait_psw::<ZArch>(DONE));
    pair.start_loop();
    pair.signal(0x02, 0);
    pair.signal(0x03, 0);
    // The PSW does not permit external interruptions.
    pair.target.set_control_register(Register::new(0), 0x4000_u64);
    assert_eq!(pair.target.run(10), Exit::Budget);

    let mut psw = running_psw::<ZArch>(LOOP);
    psw[0] = 1;
    pair.sender.write(0x1A0, &psw);
    for (mask, code) in [(0x6000_u64, "0002 1201"), (0x6000, "0002 1202")] {
        pair.target.set_control_register(Register::new(0), mask);
        pair.target.restart();
        assert_eq!(pair.target.run(10), WAIT);
        assert_eq!(pair.sender.read(0x84, 4), hex(code));
    }
    pair.target.restart();
    assert_eq!(pair.target.run(10), Exit::Budget);
}

#[test]
fn a_conditional_signal_examines_the_address_space() {
    let mut pair = Pair::<ZArch>::new();
    let mut psw = running_psw::<ZArch>(LOOP);
    psw[0] = 3;
    pair.start_loop();
    pair.sender.write(0x1A0, &psw);
    pair.target.set_control_register(Register::new(0), 0_u64);
    pair.target.set_control_register(Register::new(4), 0x1234_u64);
    pair.target.restart();
    pair.target.run(10);
    assert_eq!(pair.signal(0x13, 0x4321), (1, 0x200));
    assert_eq!(pair.signal(0x13, 0x1234), (0, 0));
    // ESA/390 does not have this order.
    assert_eq!(Pair::<Esa390>::new().signal(0x13, 0), (1, 0x02));
}

#[test]
fn a_different_cpu_changes_the_prefix() {
    let mut pair = Pair::<ZArch>::new();
    assert_eq!(pair.signal(0x0D, 0x1_0000), (1, 0x100));
    // The CPU ignores the other bits.
    assert_eq!(pair.signal(0x0D, 0xFFFF_FFFF_8000_7FFF), (0, 0));
    assert_eq!(pair.target.run(10), Exit::Stopped);
    assert_eq!(pair.target.absolute_address(0), 0x6000);
    // The program and its PSW are in the new prefix area.
    pair.sender.write_hex(0x6000 + LOOP, "47F0 0800");
    pair.sender.write(0x6000 + 0x1A0, &running_psw::<ZArch>(LOOP));
    pair.start_loop();
    // The state is more important than the address.
    assert_eq!(pair.signal(0x0D, 0x1_0000), (1, 0x200));
    // Initial CPU reset
    assert_eq!(pair.signal(0x0B, 0), (0, 0));
    assert_eq!(pair.target.run(10), Exit::Stopped);
    assert_eq!(pair.target.absolute_address(0), 0);
}

#[test]
fn the_status_has_the_format_of_z_architecture() {
    let mut pair = Pair::<ZArch>::new();
    pair.start_loop();
    for register in 0..16 {
        let number = Register::new(register);
        let value = u64::from(register) << 60 | u64::from(register);
        pair.target.set_float_register(number, value + 0x100);
        pair.target.set_general_register(register.into(), value + 0x200);
        pair.target.set_access_register(number, u32::from(register) + 0x300);
    }
    pair.target.set_control_register(Register::new(15), 0x400_u64);
    pair.target.set_clock_comparator(0x1122_3344_5566_7788);
    pair.target.float_control.0 = 0x0088_0000;
    pair.target.run(1);
    assert_eq!(pair.signal(0x09, 0), (0, 0));
    assert_eq!(pair.target.run(1), Exit::Stopped);
    assert_eq!(pair.sender.read(163, 1), [1]);

    assert_eq!(pair.signal(0x0E, 0x3001), (0, 0));
    assert_eq!(pair.target.run(1), Exit::Stopped);
    for origin in [0x1200_u64, 0x3000] {
        let read = |offset, length| pair.sender.read(origin + offset, length);
        assert_eq!(read(120, 8), hex("F000 0000 0000 010F"));
        assert_eq!(read(128 + 8, 8), hex("1000 0000 0000 0201"));
        assert_eq!(read(256, 16), running_psw::<ZArch>(LOOP));
        assert_eq!(read(280, 8), hex("0000 0000 0088 0000"));
        assert_eq!(read(304, 8), hex("0011 2233 4455 6677"));
        assert_eq!(read(320 + 60, 4), hex("0000 030F"));
        assert_eq!(read(384 + 120, 8), hex("0000 0000 0000 0400"));
    }
}

#[test]
fn the_additional_status_contains_the_vector_registers() {
    let mut pair = Pair::<ZArch>::new();
    pair.target.set_vector(VectorRegister::new(31), Vector::splat(0x3131_u16));
    assert_eq!(pair.signal(0x17, 0x3200), (1, 0x100));
    assert_eq!(pair.signal(0x17, 0x1_0000), (1, 0x100));
    assert_eq!(pair.signal(0x17, 0x3000), (0, 0));
    pair.target.run(1);
    assert_eq!(pair.sender.read(0x31F0, 16), [0x31; 16]);
}

#[test]
fn the_status_has_the_format_of_esa390() {
    let mut pair = Pair::<Esa390>::new();
    pair.start_loop();
    pair.target.set_general_register(1, 0x1111);
    pair.target.set_access_register(Register::new(2), 0x2222);
    for register in [6, 15] {
        pair.target.set_float_register(Register::new(register), 0x6666 + u64::from(register));
    }
    pair.target.float_control.0 = 0x0088_0000;
    assert_eq!(pair.signal(0x09, 0), (0, 0));
    assert_eq!(pair.target.run(1), Exit::Stopped);
    assert_eq!(pair.sender.read(256, 8), running_psw::<Esa390>(LOOP));
    assert_eq!(pair.sender.read(288 + 8, 4), hex("0000 2222"));
    assert_eq!(pair.sender.read(352 + 24, 8), hex("0000 0000 0000 666C"));
    assert_eq!(pair.sender.read(384 + 4, 4), hex("0000 1111"));
    assert_eq!(pair.sender.read(163, 1), [0]);

    // The extended status has a second area.
    assert_eq!(pair.signal(0x11, 0x2000), (1, 0x100));
    pair.sender.write_hex(0x2000 + 212, "0000 3000");
    assert_eq!(pair.signal(0x11, 0x2000), (0, 0));
    assert_eq!(pair.target.run(1), Exit::Stopped);
    assert_eq!(pair.sender.read(0x2000 + 384 + 4, 4), hex("0000 1111"));
    assert_eq!(pair.sender.read(0x3000 + 120, 12), hex("0000 0000 0000 6675 0088 0000"));
}

#[test]
fn s370_has_the_program_resets() {
    let mut pair = Pair::<S370>::new();
    pair.start_loop();
    assert_eq!(pair.signal(0x08, 0), (0, 0));
    assert_eq!(pair.target.run(1), Exit::Stopped);
    assert_eq!(Pair::<ZArch>::new().signal(0x08, 0), (1, 0x02));
}
