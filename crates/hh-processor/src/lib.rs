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
mod steering;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use clock::{Clock, ClockState};
use signals::Port;
pub use steering::{Episode, Steering};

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
    /// The guest used a function that this version does not contain.
    Unsupported(&'static str),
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
}

/// The data that identifies a CPU to the guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuIdentity {
    /// The address of the CPU in the machine.
    pub address: u16,
    /// The serial number: 24 bits.
    pub serial: u32,
    /// The machine type, for example `0x3090`.
    pub model: u16,
    /// The version code.
    pub version: u8,
}

impl Default for CpuIdentity {
    /// Returns the values that Hyperion uses if the configuration has none.
    fn default() -> Self {
        Self { address: 0, serial: 1, model: 0x0586, version: 0xFD }
    }
}

impl CpuIdentity {
    /// Returns the identification that `STIDP` stores.
    pub fn id(&self) -> u64 {
        let serial = u64::from(self.serial & 0x00FF_FFFF);
        u64::from(self.version) << 56 | serial << 32 | u64::from(self.model) << 16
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

    /// Runs instructions until the budget ends or the CPU cannot continue.
    ///
    /// - `budget`: the maximum number of instructions.
    fn run(&mut self, budget: u64) -> Exit;

    /// Returns the time until a timer can end the wait state. It returns `None` if
    /// no timer can end it.
    fn wait_time(&self) -> Option<Duration>;

    /// Connects the CPU to the other CPUs of the machine.
    ///
    /// - `port`: receives the signals of the other CPUs. Its address becomes the address of
    ///   the CPU.
    fn connect(&mut self, port: Port);

    /// Returns the connection to the other CPUs. Use [`Port::wait`] when the CPU cannot
    /// continue.
    fn port(&self) -> &Port;

    /// Changes the data that identifies the CPU to the guest.
    ///
    /// - `identity`: the new data.
    fn set_identity(&mut self, identity: CpuIdentity);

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
