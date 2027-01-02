// SPDX-License-Identifier: QPL-1.0

//! The interface between a CPU and the rest of the machine.
//!
//! The machine holds each CPU as a `Box<dyn Processor>`. Thus the operator can
//! change the architecture of a CPU while the program runs, and a different
//! execution engine can replace the interpreter.
//!
//! The machine calls [`Processor::run`] with a large budget. Thus the dynamic
//! call occurs once for many instructions, and not once for each instruction.

mod clock;
pub mod code_page;
pub mod signals;
mod state;
mod steering;
pub mod system;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use clock::{Clock, ClockState};
use signals::Port;
pub use state::{CapturedState, CpuState, ModeChange};
pub use steering::{Episode, Steering};
use system::System;

/// The reason why [`Processor::run`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The CPU completed the number of instructions in the budget.
    Budget,
    /// The CPU is in the wait state.
    Wait {
        /// An interruption can end the wait state. If this is false, the
        /// operator must restart the CPU.
        interruptible: bool,
    },
    /// The CPU is in the stopped state. The operator or a different CPU can start it.
    Stopped,
    /// Each program interruption causes a new program interruption. The CPU
    /// cannot continue.
    ProgramLoop,
    /// The guest requested a change of the architecture. The machine must replace its CPUs.
    /// See [`Processor::into_state`].
    ChangeMode(ModeChange),
    /// The guest requested a reset of the machine and a new start.
    Restart(Restart),
    /// The guest used a function that this version does not contain.
    Unsupported(&'static str),
}

/// The place of the program that runs after the guest requested a reset of the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The program is in main storage. Its PSW is at the address zero.
    Storage,
    /// The program is on a device.
    Device {
        /// The device.
        source: system::LoadDevice,
        /// Clears main storage first.
        clear: bool,
    },
}

/// Something that occurred in a CPU, for messages, traces and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A program interruption occurred.
    ProgramInterruption {
        /// The program interruption code.
        code: u16,
        /// The instruction length, in bytes. It is zero if the PSW was not valid.
        length: u8,
        /// The instruction address in the program old PSW.
        address: u64,
    },
}

/// Receives the events of a CPU.
pub trait Observer: Send {
    /// Receives one event. The CPU waits until this function returns.
    ///
    /// - `event`: what occurred.
    fn event(&mut self, event: Event);

    /// Does a command of the operator that the guest requests, and returns the response.
    /// It returns `None` if the guest is not permitted to use commands. This is the usual
    /// behavior.
    ///
    /// - `_command`: the command.
    fn command(&mut self, _command: &str) -> Option<String> {
        None
    }

    /// Receives the news that a CPU cannot continue, and that no interruption can change this.
    ///
    /// - `_cpu`: the address of the CPU.
    /// - `_reason`: the reason.
    /// - `_psw`: the PSW in its storage format.
    fn halted(&mut self, _cpu: u16, _reason: Exit, _psw: &[u8]) {}

    /// Receives a message for the operator.
    ///
    /// - `_text`: the message.
    fn message(&mut self, _text: &str) {}
}

/// An [`Observer`] that ignores all events.
#[derive(Clone, Copy, Debug, Default)]
pub struct IgnoreEvents;

impl Observer for IgnoreEvents {
    /// Ignores the event.
    ///
    /// - `_event`: what occurred.
    fn event(&mut self, _event: Event) {}
}

impl<O: Observer + ?Sized> Observer for Arc<Mutex<O>> {
    /// Gives the event to the shared observer. Thus many CPUs can use one
    /// observer.
    ///
    /// - `event`: what occurred.
    fn event(&mut self, event: Event) {
        self.lock().unwrap_or_else(PoisonError::into_inner).event(event);
    }

    /// Gives the command to the shared observer.
    ///
    /// - `command`: the command.
    fn command(&mut self, command: &str) -> Option<String> {
        self.lock().unwrap_or_else(PoisonError::into_inner).command(command)
    }

    /// Gives the news to the shared observer.
    ///
    /// - `cpu`, `reason`, `psw`: see [`Observer::halted`].
    fn halted(&mut self, cpu: u16, reason: Exit, psw: &[u8]) {
        self.lock().unwrap_or_else(PoisonError::into_inner).halted(cpu, reason, psw);
    }

    /// Gives the message to the shared observer.
    ///
    /// - `text`: the message.
    fn message(&mut self, text: &str) {
        self.lock().unwrap_or_else(PoisonError::into_inner).message(text);
    }
}

/// One guest CPU.
pub trait Processor: Send {
    /// Returns the name of the architecture, for example `z/Arch`.
    fn architecture(&self) -> &'static str;

    /// Does a CPU reset. It deletes the pending interruptions and stops the CPU, but does not
    /// change the PSW and the registers.
    fn reset(&mut self);

    /// Does an initial CPU reset. It clears the PSW, the prefix and the control
    /// registers, and stops the CPU. It does not change the general registers.
    fn initial_reset(&mut self);

    /// Does a restart interruption. The CPU can then run again.
    fn restart(&mut self);

    /// Starts a stopped CPU at the address in the current PSW.
    fn start(&mut self);

    /// Loads the PSW from the real address zero and starts the CPU. This is the last step of an
    /// initial program load. It returns false if the PSW is not valid. The CPU then stays in
    /// the stopped state.
    fn load_initial_psw(&mut self) -> bool;

    /// Runs instructions until the budget ends or the CPU cannot continue.
    ///
    /// - `budget`: the maximum number of instructions.
    fn run(&mut self, budget: u64) -> Exit;

    /// Returns the time until a timer can end the wait state. It returns `None` if
    /// no timer can end it.
    fn wait_time(&self) -> Option<Duration>;

    /// Makes the CPU a part of a machine.
    ///
    /// - `system`: the data that all CPUs of the machine share.
    /// - `address`: the address of the CPU.
    fn connect(&mut self, system: &Arc<System>, address: u16);

    /// Returns the state of the CPU, and removes the CPU.
    fn into_state(self: Box<Self>) -> CpuState;

    /// Replaces the state of the CPU.
    ///
    /// - `state`: the state of a CPU of any architecture, except S/370.
    fn set_state(&mut self, state: CpuState);

    /// Returns the connection to the other CPUs. Use [`Port::wait`] when the CPU cannot
    /// continue.
    fn port(&self) -> &Port;

    /// Returns the number of instructions that the CPU completed or tried.
    fn instruction_count(&self) -> u64;

    /// Returns a general register, as 64 bits.
    ///
    /// - `register`: the register number, 0 to 15.
    fn general_register(&self, register: usize) -> u64;

    /// Changes all 64 bits of a general register.
    ///
    /// - `register`: the register number, 0 to 15.
    /// - `value`: the new value.
    fn set_general_register(&mut self, register: usize, value: u64);

    /// Returns a control register, as 64 bits.
    ///
    /// - `register`: the register number, 0 to 15.
    fn control_register(&self, register: usize) -> u64;

    /// Changes a control register. The CPU ignores the bits that its architecture does not
    /// have.
    ///
    /// - `register`: the register number, 0 to 15.
    /// - `value`: the new value.
    fn change_control_register(&mut self, register: usize, value: u64);

    /// Returns an access register. In S/370, it is always zero.
    ///
    /// - `register`: the register number, 0 to 15.
    fn access_register(&self, register: usize) -> u32;

    /// Returns a floating-point register.
    ///
    /// - `register`: the register number, 0 to 15.
    fn float_register(&self, register: usize) -> u64;

    /// Changes a real address into an absolute address.
    ///
    /// - `real`: the real address.
    fn absolute_address(&self, real: u64) -> u64;

    /// Changes the absolute address of the prefix area. The CPU ignores the
    /// bits that are smaller than one prefix area.
    ///
    /// - `address`: the absolute address.
    fn set_prefix(&mut self, address: u64);

    /// Returns the PSW in its storage format: 8 or 16 bytes.
    fn psw(&self) -> Vec<u8>;

    /// Replaces the receiver of events.
    ///
    /// - `observer`: the new receiver.
    fn observe(&mut self, observer: Box<dyn Observer>);
}
