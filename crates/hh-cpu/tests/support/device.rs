// SPDX-License-Identifier: QPL-1.0

//! A synthetic device, for the tests of input and output.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_cpu::Arch;
use hh_processor::{Exit, Processor};

use super::Machine;

/// Waits until the program halts the operation.
const WAIT: u8 = 0x0A;
const WRITE: u8 = 0x01;
const READ: u8 = 0x02;
/// The record that the read command gives.
pub const RECORD: &[u8] = b"RECORD";

/// The synthetic device.
pub struct Unit {
    sense: Sense,
    /// The records that the program wrote.
    written: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl ControlUnit for Unit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        code == code::NO_OPERATION
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        match command.code {
            WRITE => {
                let mut record = vec![0; data.remaining()];
                data.take(&mut record);
                self.written.lock().unwrap().push(record);
            }
            READ => {
                data.put(RECORD);
            }
            WAIT => while !data.wait(Duration::from_secs(10)) {},
            _ => return self.sense.fail(Sense::COMMAND_REJECT),
        }
        UnitStatus::COMPLETE
    }
}

/// The parts of a device that a test uses.
pub struct Device {
    pub line: DeviceLine,
    pub written: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl<A: Arch> Machine<A> {
    /// Adds a synthetic device.
    ///
    /// - `set`: the subchannel set.
    /// - `number`: the device number.
    pub fn attach(&self, set: u8, number: u16) -> Device {
        let written = Arc::default();
        let mut device = None;
        let make = |line| {
            device = Some(Device { line, written: Arc::clone(&written) });
            Box::new(Unit { sense: Sense::new(1), written }) as Box<dyn ControlUnit>
        };
        self.cpu.system().channels.attach(set, number, make).unwrap();
        device.unwrap()
    }

    /// Runs a program as [`Machine::run_with`] does, but continues after a wait state in which
    /// the CPU permits interruptions.
    pub fn run_with_waits(&mut self, program: &str, change: impl FnOnce(&mut [u8])) -> Exit {
        const LIMIT: Duration = Duration::from_secs(20);
        self.cpu.port().acknowledge();
        let mut exit = self.run_with(program, change);
        while exit == (Exit::Wait { interruptible: true }) {
            self.cpu.port().wait(LIMIT);
            self.cpu.port().acknowledge();
            exit = self.cpu.run(100_000);
        }
        exit
    }
}
