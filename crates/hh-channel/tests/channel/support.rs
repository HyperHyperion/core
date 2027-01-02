// SPDX-License-Identifier: QPL-1.0

//! A channel subsystem with one synthetic device, for the tests.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use hh_channel::{
    ChannelMode, ChannelSubsystem, Command, ControlUnit, DeviceLine, Interruption, Outcome,
    PathControl, PathFlags, Request, RequestFlags, Response, Sense, Subchannel, Transfer,
    UnitStatus,
};
use hh_storage::{MainStorage, PAGE_SIZE};

/// The command codes of the synthetic device.
pub mod code {
    pub const WRITE: u8 = 0x01;
    pub const READ: u8 = 0x02;
    pub const READ_BACKWARD: u8 = 0x0C;
    /// Moves no data.
    pub const CONTROL: u8 = 0x07;
    /// Ends with the status modifier.
    pub const SEARCH: u8 = 0x31;
    /// Waits until the program ends the operation.
    pub const WAIT: u8 = 0x0A;
    /// Asks for a retry two times.
    pub const RETRY: u8 = 0x12;
    /// Reads the record in parts of three bytes.
    pub const READ_PARTS: u8 = 0x22;
}

/// The data of the device that the test can see.
#[derive(Default)]
pub struct Medium {
    /// The record that the next read command gives.
    pub record: Vec<u8>,
    /// The records that the program wrote.
    pub written: Vec<Vec<u8>>,
    /// The commands that the device got.
    pub commands: Vec<Command>,
    /// The number of channel programs that began and ended.
    pub programs: (u32, u32),
}

/// The synthetic device.
struct Unit {
    medium: Arc<Mutex<Medium>>,
    sense: Sense,
    retries: u32,
    halt_status: Option<UnitStatus>,
}

impl ControlUnit for Unit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        matches!(code, hh_channel::code::NO_OPERATION | code::CONTROL)
    }

    fn identifier(&self) -> &[u8] {
        &[0xFF, 0x12, 0x34, 0x01]
    }

    fn halt_status(&self) -> Option<UnitStatus> {
        self.halt_status
    }

    fn begin(&mut self) {
        self.medium.lock().unwrap().programs.0 += 1;
    }

    fn end(&mut self) {
        self.medium.lock().unwrap().programs.1 += 1;
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let mut medium = self.medium.lock().unwrap();
        medium.commands.push(*command);
        match command.code {
            code::WRITE | code::SEARCH => {
                let mut record = vec![0; 100];
                let length = data.take(&mut record);
                record.truncate(length);
                medium.written.push(record);
                if command.code == code::SEARCH {
                    return UnitStatus::COMPLETE | UnitStatus::MODIFIER;
                }
            }
            code::READ | code::READ_BACKWARD => {
                data.put(&medium.record);
            }
            code::READ_PARTS => {
                medium.record.chunks(3).all(|part| data.put(part));
            }
            code::CONTROL => {}
            code::WAIT => {
                drop(medium);
                while !data.wait(Duration::from_secs(10)) {}
            }
            code::RETRY => {
                self.retries += 1;
                data.put(&medium.record);
                if !self.retries.is_multiple_of(3) {
                    return UnitStatus::RETRY;
                }
            }
            _ => return self.sense.fail(Sense::COMMAND_REJECT),
        }
        UnitStatus::COMPLETE
    }
}

/// The machine for a test.
pub struct Bench {
    pub storage: Arc<MainStorage>,
    pub channels: ChannelSubsystem,
    pub subchannel: Arc<Subchannel>,
    pub medium: Arc<Mutex<Medium>>,
    pub line: DeviceLine,
    /// The listener counts the interruptions.
    arrived: Arc<(Mutex<u32>, Condvar)>,
}

/// The address of the channel program in the tests.
pub const PROGRAM: u32 = 0x1000;
/// The device number.
pub const DEVICE: u16 = 0x0190;
/// The interruption parameter.
pub const PARAMETER: u32 = 0xCAFE_0001;

impl Bench {
    /// Makes a machine with an enabled subchannel.
    ///
    /// - `mode`: the type of the channels.
    pub fn new(mode: ChannelMode) -> Self {
        Self::with_halt_status(mode, None)
    }

    /// Makes a machine with a device that can give a status after the halt function.
    ///
    /// - `mode`: the type of the channels.
    /// - `halt_status`: the status.
    pub fn with_halt_status(mode: ChannelMode, halt_status: Option<UnitStatus>) -> Self {
        let storage = Arc::new(MainStorage::new(16 * PAGE_SIZE).unwrap());
        let channels = ChannelSubsystem::new(Arc::clone(&storage), mode);
        let arrived = Arc::new((Mutex::new(0), Condvar::new()));
        let listener = Arc::clone(&arrived);
        channels.on_interruption(move || {
            *listener.0.lock().unwrap() += 1;
            listener.1.notify_all();
        });
        let medium = Arc::new(Mutex::new(Medium::default()));
        let line = DeviceLine::default();
        let unit =
            Unit { medium: Arc::clone(&medium), sense: Sense::new(4), retries: 0, halt_status };
        let subchannel = channels.attach(0, DEVICE, &line, Box::new(unit)).unwrap();
        let bench = Self { storage, channels, subchannel, medium, line, arrived };
        bench.modify(PathFlags::ENABLED, 0);
        bench
    }

    /// Changes the path management control word.
    ///
    /// - `flags`: the new flags.
    /// - `options`: the new options.
    pub fn modify(&self, flags: PathFlags, options: u8) {
        let (path, _) = self.subchannel.store();
        assert_eq!(
            self.subchannel.modify(&PathControl { flags, options, ..path }),
            Outcome::Accepted
        );
    }

    /// Stores a channel program with format 1 at [`PROGRAM`].
    ///
    /// - `commands`: the code, flags, count and address of each command.
    pub fn program(&self, commands: &[(u8, u8, u16, u32)]) {
        for (index, &(code, flags, count, address)) in commands.iter().enumerate() {
            let first = u32::from_be_bytes([code, flags, 0, 0]) | u32::from(count);
            self.store(PROGRAM + 8 * index as u32, u64::from(first) << 32 | u64::from(address));
        }
    }

    /// Stores a doubleword.
    ///
    /// - `address`: the address.
    /// - `value`: the value.
    pub fn store(&self, address: u32, value: u64) {
        self.storage.store(u64::from(address), value).unwrap();
    }

    /// Returns bytes of main storage.
    ///
    /// - `address`: the address of the first byte.
    /// - `length`: the number of bytes.
    pub fn read(&self, address: u64, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        self.storage.read(address, &mut bytes).unwrap();
        bytes
    }

    /// Starts the channel program at [`PROGRAM`].
    ///
    /// - `flags`: the options of the request. This function adds format 1 and a channel path.
    pub fn start(&self, flags: RequestFlags) -> Outcome {
        self.subchannel.start(&Request {
            parameter: PARAMETER,
            flags: flags | RequestFlags::FORMAT_1 | RequestFlags(0x8000),
            program: PROGRAM,
            ..Request::default()
        })
    }

    /// Waits for an interruption of any class, and accepts it.
    pub fn interruption(&self) -> Interruption {
        loop {
            let seen = *self.arrived.0.lock().unwrap();
            if let Some(interruption) = self.channels.accept_interruption(u32::MAX, None) {
                return interruption;
            }
            // The listener uses the same lock. Thus this function must not hold it while it
            // calls the channel subsystem.
            let count = self.arrived.0.lock().unwrap();
            let limit = Duration::from_secs(20);
            let wait = self.arrived.1.wait_timeout_while(count, limit, |count| *count == seen);
            assert!(!wait.unwrap().1.timed_out(), "no interruption occurred");
        }
    }

    /// Waits for an interruption, and returns the status.
    pub fn status(&self) -> Response {
        let interruption = self.interruption();
        let (outcome, response) = interruption.subchannel.test();
        assert_eq!(outcome, Outcome::Accepted);
        response.unwrap()
    }

    /// Stores a channel program, starts it, and returns the status at its end.
    ///
    /// - `flags`: see [`Bench::start`].
    /// - `commands`: see [`Bench::program`].
    pub fn run(&self, flags: RequestFlags, commands: &[(u8, u8, u16, u32)]) -> Response {
        self.program(commands);
        assert_eq!(self.start(flags), Outcome::Accepted);
        self.status()
    }
}
