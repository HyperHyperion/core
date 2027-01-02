// SPDX-License-Identifier: QPL-1.0
// COMMADPT.C   (C) Copyright Roger Bowler & Others, 2002-2012
//              (C) Copyright, MHP, 2007-2008 (see below)
//              TTY Mode Additions (C) Copyright, 2007 MHP <ikj1234i at yahoo dot com>
//              2741 Mode Additions (C) Copyright, 2008 MHP <ikj1234i at yahoo dot com>
// Translated to Rust from commadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! One line of the communication adapter 2703. Each line has a device number.
//!
//! The program itself does the protocol of the line. The commands only enable the line, and move
//! bytes.

use std::cell::RefCell;
use std::net::SocketAddrV4;
use std::sync::Arc;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_devices::communication::line::{
    Code, Ending, Line, Options, Protocol, StartStopOptions, Terminal,
};
use hh_host::pair::resolve;
use hh_text::operand::hex_bytes;

use crate::arguments::{Argument, host_error};
use crate::device::identifier;
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel};

/// The command codes.
mod command {
    pub const WRITE: u8 = 0x01;
    pub const READ: u8 = 0x02;
    /// Waits until there is input.
    pub const PREPARE: u8 = 0x06;
    /// Asks the stations of a list for data.
    pub const POLL: u8 = 0x09;
    /// Reads without a time limit.
    pub const INHIBIT: u8 = 0x0A;
    /// Writes, and interrupts the other end. Here it is the same as [`WRITE`].
    pub const BREAK: u8 = 0x0D;
    pub const SET_MODE: u8 = 0x23;
    pub const ENABLE: u8 = 0x27;
    pub const DIAL: u8 = 0x29;
    pub const DISABLE: u8 = 0x2F;
}

/// The sense byte for the end of a time limit.
const TIME_OUT: u8 = 0x01;
/// The longest block that the program can write.
const LONGEST_BLOCK: usize = 0xFFFF;
/// The largest number of digits and separators of a call.
const LONGEST_NUMBER: usize = 32;
/// The time before a typewriter 2741 can send a line. The system APL\360 is not ready for a
/// line that arrives at the start of the command.
const TURNAROUND_TIME: Duration = Duration::from_millis(10);
/// The time limits of the original device.
const READ_LIMIT: Duration = Duration::from_secs(3);
const START_STOP_READ_LIMIT: Duration = Duration::from_secs(28);
/// The arguments that have no function here.
const WITHOUT_FUNCTION: [&str; 2] = ["eto", "ka"];

/// The type of the line.
pub(crate) struct CommunicationAdapterType;

impl DeviceType for CommunicationAdapterType {
    fn names(&self) -> &'static [&'static str] {
        &["2703"]
    }

    fn create(
        &self,
        _: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let arguments = Arguments::read(arguments)?;
        let has_typewriter = arguments.is_start_stop
            && arguments.start_stop.terminal != StartStopOptions::default().terminal;
        let number = environment.location.number;
        let options = arguments.options(number)?;
        let name = options.address.clone().unwrap_or_default();
        let (tell, page) = (environment.tell.clone(), environment.page);
        let tell = Box::new(move |text| tell(text));
        let connection = Arc::new(Line::open(options, page, tell).map_err(host_error(&name))?);
        line.on_reset(connection.waker());
        let unit = AdapterUnit {
            line: Arc::clone(&connection),
            sense: Sense::new(2),
            identifier: environment
                .identifies_old_devices
                .then(|| identifier((0x2703, 0), (0x2703, 0))),
            has_typewriter,
        };
        Ok(Device { unit: Box::new(unit), panel: Box::new(AdapterPanel(connection)) })
    }
}

/// How the line gets its connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dial {
    /// The line always has the same other end.
    Leased,
    /// The other end calls.
    In,
    /// The program calls.
    Out,
    /// Both can call.
    Both,
}

/// The arguments of a line.
struct Arguments {
    dial: Dial,
    local: (Option<String>, Option<u16>),
    remote: (Option<String>, Option<u16>),
    /// The time limits. The inner value is `None` if there is no limit.
    read_limit: Option<Option<Duration>>,
    poll_limit: Option<Duration>,
    has_enable_limit: bool,
    is_start_stop: bool,
    /// The program for APL is at the other end.
    is_apl: bool,
    /// The type `term=2741`.
    is_typewriter: bool,
    code: Code,
    start_stop: StartStopOptions,
}

impl Arguments {
    /// Reads the arguments.
    ///
    /// - `arguments`: the arguments.
    fn read(arguments: &[String]) -> Result<Self, ConfigurationError> {
        let mut result = Self {
            dial: Dial::Out,
            local: (None, None),
            remote: (None, None),
            read_limit: None,
            poll_limit: Some(READ_LIMIT),
            has_enable_limit: false,
            is_start_stop: false,
            is_apl: false,
            is_typewriter: false,
            code: Code::default(),
            start_stop: StartStopOptions::default(),
        };
        for argument in Argument::all(arguments, 0) {
            let (key, value) = argument.text.split_once('=').ok_or_else(|| argument.unknown())?;
            result.add(argument, &key.to_ascii_lowercase(), value)?;
        }
        let terminal = &mut result.start_stop.terminal;
        if result.is_apl {
            *terminal = Terminal::Apl;
        } else if result.is_typewriter {
            *terminal = Terminal::Selectric(result.code);
        }
        Ok(result)
    }

    /// Reads one argument.
    ///
    /// - `argument`: the argument.
    /// - `key`: the name, in lowercase letters.
    /// - `value`: the value.
    fn add(
        &mut self,
        argument: Argument<'_>,
        key: &str,
        value: &str,
    ) -> Result<(), ConfigurationError> {
        let terminal = &mut self.start_stop;
        let word = value.to_ascii_lowercase();
        match key {
            "lport" => self.local.1 = Some(argument.number(value, |_| true)?),
            "rport" => self.remote.1 = Some(argument.number(value, |_| true)?),
            "lhost" => self.local.0 = Some(value.to_owned()).filter(|host| host != "*"),
            "rhost" => self.remote.0 = Some(value.to_owned()).filter(|host| host != "*"),
            "dial" | "switched" => {
                self.dial = match word.as_str() {
                    "yes" | "1" | "inout" => Dial::Both,
                    "no" | "0" => Dial::Leased,
                    "in" => Dial::In,
                    "out" => Dial::Out,
                    _ => return Err(argument.error("the value must be no, in, out or inout")),
                };
            }
            "rto" => self.read_limit = Some(time_limit(argument, value)?),
            "pto" => self.poll_limit = time_limit(argument, value)?,
            "lnctl" => {
                self.is_start_stop = match word.as_str() {
                    "tele2" | "ibm1" => true,
                    "bsc" => false,
                    _ => return Err(argument.error("the value must be tele2, ibm1 or bsc")),
                };
            }
            "term" => {
                (self.is_typewriter, self.is_apl) = match word.as_str() {
                    "tty" => (false, false),
                    "2741" => (true, false),
                    "rxvt4apl" => (true, true),
                    _ => return Err(argument.error("the value must be tty, 2741 or rxvt4apl")),
                };
            }
            "code" => {
                self.code = match word.as_str() {
                    "corr" => Code::Correspondence,
                    "ebcd" => Code::ExtendedDecimal,
                    "none" => Code::Unchanged,
                    _ => return Err(argument.error("the value must be corr, ebcd or none")),
                };
            }
            "uctrans" => terminal.is_uppercase = argument.switch(value)?,
            "skip" => terminal.skipped_output = characters(argument, value, 256)?,
            "iskip" => terminal.skipped_input = characters(argument, value, 256)?,
            "prepend" => terminal.prefix = characters(argument, value, 4)?,
            "append" => terminal.suffix = characters(argument, value, 4)?,
            "eol" => terminal.line_end = characters(argument, value, 1)?[0],
            "bs" => terminal.edits = is_simple(argument, &word)?,
            "break" => terminal.has_break_key = is_simple(argument, &word)?,
            "crlf" => terminal.adds_line_feed = argument.switch(value)?,
            "sendcr" => terminal.returns_carriage = argument.switch(value)?,
            "binary" => terminal.is_binary = argument.switch(value)?,
            "crlf2cr" => terminal.removes_line_feed = argument.switch(value)?,
            key if WITHOUT_FUNCTION.contains(&key) => self.has_enable_limit |= key == "eto",
            _ => return Err(argument.unknown()),
        }
        Ok(())
    }

    /// Returns the properties of the line. Hyperion ignores the addresses that the type of the
    /// connection does not use, and this function does the same.
    ///
    /// - `number`: the device number.
    fn options(self, number: u16) -> Result<Options, ConfigurationError> {
        if self.dial == Dial::Leased && self.has_enable_limit {
            return Err(ConfigurationError::Conflict("dial=no", "eto"));
        }
        let address = match (self.dial, self.local) {
            (Dial::Out, _) => None,
            (_, (_, None)) => return Err(ConfigurationError::Missing("the argument lport")),
            (_, (None, Some(port))) => Some(port.to_string()),
            (_, (Some(host), Some(port))) => Some(format!("{host}:{port}")),
        };
        let remote = if self.dial == Dial::Leased { Some(remote(self.remote)?) } else { None };
        let (protocol, limit) = if self.is_start_stop {
            (Protocol::StartStop(self.start_stop), START_STOP_READ_LIMIT)
        } else {
            (Protocol::Bisync, READ_LIMIT)
        };
        Ok(Options {
            protocol,
            address,
            remote,
            can_call: matches!(self.dial, Dial::Out | Dial::Both),
            read_limit: self.read_limit.unwrap_or(Some(limit)),
            poll_limit: self.poll_limit,
            greeting: format!("Connected to the line {number:04X}"),
        })
    }
}

/// Returns the address of the other end of a leased line.
///
/// - `address`: the name of the computer, and the port.
fn remote(address: (Option<String>, Option<u16>)) -> Result<SocketAddrV4, ConfigurationError> {
    let port = address.1.ok_or(ConfigurationError::Missing("the argument rport"))?;
    let host = address.0.ok_or(ConfigurationError::Missing("the argument rhost"))?;
    resolve(&host, port).map_err(host_error(&host))
}

/// Reads a time limit. Zero is no limit.
///
/// - `argument`: the argument.
/// - `value`: the number of milliseconds. A negative number is the same as the shortest time.
fn time_limit(argument: Argument<'_>, value: &str) -> Result<Option<Duration>, ConfigurationError> {
    let time = argument.number::<i32>(value, |_| true)?;
    Ok((time != 0).then(|| Duration::from_millis(u64::try_from(time).unwrap_or(0))))
}

/// Reads characters that are hexadecimal numbers.
///
/// - `argument`: the argument.
/// - `value`: the digits.
/// - `limit`: the largest number of characters.
fn characters(
    argument: Argument<'_>,
    value: &str,
    limit: usize,
) -> Result<Vec<u8>, ConfigurationError> {
    hex_bytes(value)
        .filter(|characters| (1..=limit).contains(&characters.len()))
        .ok_or_else(|| argument.error("the value is not a correct list of hexadecimal bytes"))
}

/// Reads an argument that has only the value `dumb`.
///
/// - `argument`: the argument.
/// - `word`: the value, in lowercase letters.
fn is_simple(argument: Argument<'_>, word: &str) -> Result<bool, ConfigurationError> {
    if word == "dumb" { Ok(true) } else { Err(argument.error("the value must be dumb")) }
}

/// The control unit of a line.
struct AdapterUnit {
    line: Arc<Line>,
    sense: Sense,
    identifier: Option<[u8; 7]>,
    has_typewriter: bool,
}

/// Returns the status and the sense bytes for the end of an operation.
///
/// - `ending`: the end.
fn status(ending: Ending) -> (UnitStatus, [u8; 2]) {
    let status = match ending {
        Ending::Complete => UnitStatus::COMPLETE,
        Ending::Exception => UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION,
        Ending::Skip => UnitStatus::COMPLETE | UnitStatus::MODIFIER,
        _ => UnitStatus::FAILED,
    };
    // The second byte tells the reason.
    let sense = match ending {
        Ending::Complete | Ending::Exception | Ending::Skip => [0, 0],
        Ending::Intervention => [Sense::INTERVENTION_REQUIRED, 0],
        Ending::CannotAnswer => [Sense::INTERVENTION_REQUIRED, 0x2E],
        Ending::NoAnswer => [Sense::INTERVENTION_REQUIRED, 0x21],
        Ending::TimeOut => [TIME_OUT, 0xE3],
        Ending::BadList => [Sense::DATA_CHECK, 0x84],
        Ending::Rejected => [Sense::COMMAND_REJECT, 0],
        Ending::CannotCall => [Sense::COMMAND_REJECT, 0x04],
        Ending::IsEnabled => [Sense::COMMAND_REJECT, 0x05],
        Ending::NotEnabled => [Sense::COMMAND_REJECT, 0x06],
    };
    (status, sense)
}

impl AdapterUnit {
    /// Does one command.
    ///
    /// - `code`: the command code.
    /// - `data`: the data of the command.
    fn operate(&self, code: u8, data: &mut Transfer<'_>) -> Ending {
        let line = &*self.line;
        match code {
            command::ENABLE => {
                data.ignore_rest();
                line.enable(&|| data.is_stopped())
            }
            command::DISABLE => {
                data.ignore_rest();
                line.disable();
                Ending::Complete
            }
            command::SET_MODE => line.set_mode(|| {
                let mut mode = [0];
                data.take(&mut mode);
                mode[0]
            }),
            command::DIAL => {
                let number = data.take_all(LONGEST_NUMBER);
                line.dial(&number, &|| data.is_stopped())
            }
            command::PREPARE => line.prepare(&|| data.is_stopped()),
            command::POLL => {
                let data = RefCell::new(data);
                let mut next = || {
                    let mut byte = [0];
                    (data.borrow_mut().take(&mut byte) == 1).then_some(byte[0])
                };
                line.poll(&mut next, &|| data.borrow().is_stopped())
            }
            command::READ | command::INHIBIT => {
                if self.has_typewriter {
                    data.wait(TURNAROUND_TIME);
                }
                let reply = line.read(code == command::READ, &|| data.is_stopped());
                let count = data.put_part(&reply.data);
                if count < reply.data.len() {
                    line.keep(&reply.data[count..]);
                }
                reply.ending
            }
            command::WRITE | command::BREAK => line.write(&data.take_all(LONGEST_BLOCK)),
            _ => Ending::Rejected,
        }
    }
}

impl ControlUnit for AdapterUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        self.identifier.as_ref().map_or(&[], |identifier| identifier)
    }

    fn halt_status(&self) -> Option<UnitStatus> {
        // TCAM ends the wait for input with this function, and examines the status.
        Some(UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION)
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let (status, [first, second]) = status(self.operate(command.code, data));
        if status == UnitStatus::FAILED {
            self.sense.fail(first);
            self.sense.bytes_mut()[1] = second;
        }
        status
    }
}

/// The side for the operator.
struct AdapterPanel(Arc<Line>);

impl Panel for AdapterPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::CommunicationLine
    }

    fn describe(&self) -> String {
        self.0.to_string()
    }
}
