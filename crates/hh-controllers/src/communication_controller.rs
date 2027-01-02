// SPDX-License-Identifier: QPL-1.0
// COMM3705.C   (C) Copyright Roger Bowler, 2008-2012
//              (C) Copyright MHP, 2007 (see below)
// comm3705.c - (C) Copyright 2007 by MHP <ikj1234i at yahoo dot com>
// Translated to Rust from comm3705.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The communications controller 3705, and the controller 3791 on a channel.
//!
//! The commands only move messages. The program reads when it gets the status "attention". If it
//! does not read, [`Pacer`] asks again, but slower each time.

use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Outcome, Sense, Transfer, UnitStatus};
use hh_devices::communication::network::{Node, Options, SMALLEST_BLOCK};
use hh_devices::communication::unit::{Format, SUBAREA_SHIFT};
use hh_devices::communication::{FrontEnd, Trace};
use hh_text::{CodePage, GUEST_BLANK};

use crate::arguments::{Argument, host_error};
use crate::device::lock;
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel};

/// The command codes.
mod command {
    pub const WRITE: u8 = 0x01;
    pub const READ: u8 = 0x02;
    /// The controller 3791 has this command, but it has no function here.
    pub const WRITE_BLOCK: u8 = 0x05;
    pub const WRITE_BREAK: u8 = 0x09;
    /// The commands that start the control program of the controller, and the commands that
    /// synchronize it with the program. They have no function here.
    pub const WITHOUT_FUNCTION: [u8; 5] = [0x31, 0x32, 0x51, 0x52, 0x93];
}

/// The longest block that the program can write.
const LONGEST_BLOCK: usize = 0xFFFF;
/// The number of requests for attention without an answer after which the controller waits.
const LAST_REQUEST: u32 = 10;
/// The longest time before a request for attention.
const LONGEST_DELAY: Duration = Duration::from_millis(999);
/// The arguments for the type 2703, which Hyperion also accepts for this type. They have no
/// function.
const WITHOUT_FUNCTION: [&str; 8] =
    ["rport", "rhost", "dial", "rto", "pto", "eto", "switched", "lnctl"];

/// The type of the controller.
pub(crate) struct CommunicationControllerType;

impl DeviceType for CommunicationControllerType {
    fn names(&self) -> &'static [&'static str] {
        &["3705"]
    }

    fn create(
        &self,
        _: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let arguments = Arguments::read(arguments, environment.page)?;
        let pacer = Arc::new(Pacer { speed: arguments.speed, ..Pacer::default() });
        let listener = Arc::clone(&pacer);
        let tell = environment.tell.clone();
        let front_end = FrontEnd::open(
            arguments.options(),
            environment.terminals,
            &arguments.address,
            format!("This terminal uses the controller {:04X}", environment.location.number),
            arguments.is_traced.then(|| -> Trace { Box::new(move |text| tell(text)) }),
            move || listener.notify(),
        );
        let front_end = Arc::new(front_end.map_err(host_error(&arguments.address))?);
        let (requests, line, has_message) =
            (Arc::clone(&pacer), line.clone(), front_end.message_test());
        let unit = CommunicationUnit {
            front_end: Arc::clone(&front_end),
            pacer,
            sense: Sense::new(2),
            block: Vec::new(),
        };
        thread::Builder::new()
            .name("attention".to_owned())
            .spawn(move || requests.run(&line, has_message))
            .map_err(host_error("3705"))?;
        let panel = CommunicationPanel { front_end, is_local: arguments.is_local };
        Ok(Device { unit: Box::new(unit), panel: Box::new(panel) })
    }
}

/// The arguments of a controller.
struct Arguments {
    address: String,
    /// The local and the remote controller.
    nodes: [Node; 2],
    /// The type and the number of the unit.
    identification: (u32, u32),
    block: usize,
    /// See [`Pacer::speed`].
    speed: u32,
    is_local: bool,
    is_traced: bool,
}

impl Arguments {
    /// Reads the arguments.
    ///
    /// - `arguments`: the arguments.
    /// - `page`: the character sets.
    fn read(arguments: &[String], page: &CodePage) -> Result<Self, ConfigurationError> {
        let node = |subarea, text| Node { subarea, name: name(text, page) };
        let mut result = Self {
            address: String::new(),
            nodes: [node(7, "MHP3705"), node(8, "MHPRMT1")],
            identification: (0x017, 0x00017),
            block: 256,
            speed: 0,
            is_local: false,
            is_traced: false,
        };
        let (mut host, mut port) = (None, None);
        for argument in Argument::all(arguments, 0) {
            let (key, value) = argument.text.split_once('=').ok_or_else(|| argument.unknown())?;
            match key.to_ascii_lowercase().as_str() {
                "lport" => port = Some(argument.number::<u16>(value, |_| true)?),
                "lhost" => host = Some(value).filter(|host| *host != "*"),
                "debug" => result.is_traced = switch(argument, value)?,
                "emu3791" => result.is_local = switch(argument, value)?,
                "locsuba" => result.nodes[0].subarea = subarea(argument, value)?,
                "rmtsuba" => result.nodes[1].subarea = subarea(argument, value)?,
                "locncpnm" => result.nodes[0].name = checked_name(argument, value, page)?,
                "rmtncpnm" => result.nodes[1].name = checked_name(argument, value, page)?,
                "idblk" => result.identification.0 = hexadecimal(argument, value, 12)?,
                "idnum" => result.identification.1 = hexadecimal(argument, value, 20)?,
                "unitsz" => {
                    let range = SMALLEST_BLOCK..=LONGEST_BLOCK;
                    result.block = argument.number(value, |size| range.contains(&size))?;
                }
                "ackspeed" => result.speed = argument.number(value, |_| true)?,
                key if WITHOUT_FUNCTION.contains(&key) => {}
                _ => return Err(argument.unknown()),
            }
        }
        let port = port.ok_or(ConfigurationError::Missing("the argument lport"))?;
        result.address = host.map_or(port.to_string(), |host| format!("{host}:{port}"));
        Ok(result)
    }

    /// Returns the properties of the network.
    fn options(&self) -> Options {
        let subarea = u16::from(self.nodes[0].subarea) << SUBAREA_SHIFT;
        Options {
            nodes: self.nodes,
            identification: self.identification.0 << 20 | self.identification.1,
            block: self.block,
            format: if self.is_local { Format::Local(subarea) } else { Format::Complete },
        }
    }
}

/// Converts the name of a control program to the character set of the guest.
///
/// - `text`: the name, which has a maximum of eight characters.
/// - `page`: the character sets.
fn name(text: &str, page: &CodePage) -> [u8; 8] {
    let mut name = [GUEST_BLANK; 8];
    let part = &mut name[..text.len()];
    part.copy_from_slice(text.as_bytes());
    page.encode(part);
    name
}

/// Reads the name of a control program.
///
/// - `argument`: the argument.
/// - `value`: the name.
/// - `page`: the character sets.
fn checked_name(
    argument: Argument<'_>,
    value: &str,
    page: &CodePage,
) -> Result<[u8; 8], ConfigurationError> {
    if !value.is_ascii() || !(1..=8).contains(&value.len()) {
        return Err(argument.error("the name must have 1 to 8 characters"));
    }
    Ok(name(value, page))
}

/// Reads the number of a subarea.
///
/// - `argument`: the argument.
/// - `value`: the digits.
fn subarea(argument: Argument<'_>, value: &str) -> Result<u8, ConfigurationError> {
    argument.number(value, |number| (1..=31).contains(&number))
}

/// Reads the answer to a question.
///
/// - `argument`: the argument.
/// - `value`: the answer.
fn switch(argument: Argument<'_>, value: &str) -> Result<bool, ConfigurationError> {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "y" | "1" => Ok(true),
        "no" | "n" | "0" => Ok(false),
        _ => Err(argument.error("the value must be yes or no")),
    }
}

/// Reads a hexadecimal number.
///
/// - `argument`: the argument.
/// - `value`: the digits.
/// - `bits`: the largest number of bits.
fn hexadecimal(argument: Argument<'_>, value: &str, bits: u32) -> Result<u32, ConfigurationError> {
    let number = u32::from_str_radix(value, 16).ok().filter(|number| number >> bits == 0);
    number.ok_or_else(|| argument.error("the value is not a correct hexadecimal number"))
}

/// The state of the requests for attention.
#[derive(Default)]
struct Requests {
    /// The number of requests after the last command of the program.
    unanswered: u32,
    /// The machine removed the device.
    has_ended: bool,
}

/// Asks the program to read the messages.
#[derive(Default)]
struct Pacer {
    /// The time in microseconds that controls the speed. Zero selects the slow method, which
    /// all programs accept.
    speed: u32,
    requests: Mutex<Requests>,
    changed: Condvar,
}

impl Pacer {
    /// Returns the time before a request for attention.
    ///
    /// - `unanswered`: the number of requests without an answer.
    fn delay(&self, unanswered: u32) -> Duration {
        let delay = match self.speed {
            0 => 50_000 + 100_000 * u64::from(unanswered),
            speed => (u64::from(unanswered).pow(2) + 1) * u64::from(speed),
        };
        Duration::from_micros(delay).min(LONGEST_DELAY)
    }

    /// Tells the thread that there is a new message.
    fn notify(&self) {
        // The thread cannot be between its test and its wait while this function has the lock.
        drop(lock(&self.requests));
        self.changed.notify_all();
    }

    /// Tells the thread about a command of the program.
    fn acknowledge(&self) {
        lock(&self.requests).unanswered = 0;
        self.changed.notify_all();
    }

    /// Ends the thread.
    fn stop(&self) {
        lock(&self.requests).has_ended = true;
        self.changed.notify_all();
    }

    /// Asks the program for attention while there are messages.
    ///
    /// - `line`: the line of the device.
    /// - `has_message`: returns true if the program can read a message.
    fn run(&self, line: &DeviceLine, has_message: impl Fn() -> bool) {
        let mut requests = lock(&self.requests);
        loop {
            requests = self
                .changed
                .wait_while(requests, |requests| {
                    let can_ask = requests.unanswered < LAST_REQUEST && has_message();
                    !requests.has_ended && !can_ask
                })
                .unwrap_or_else(|error| error.into_inner());
            let delay = self.delay(requests.unanswered);
            requests = self
                .changed
                .wait_timeout_while(requests, delay, |requests| !requests.has_ended)
                .unwrap_or_else(|error| error.into_inner())
                .0;
            if requests.has_ended {
                return;
            }
            // The program can read while the thread has no lock.
            drop(requests);
            let is_accepted = has_message() && line.present(UnitStatus::ATTENTION) != Outcome::Busy;
            requests = lock(&self.requests);
            requests.unanswered += u32::from(is_accepted);
        }
    }
}

/// The control unit.
struct CommunicationUnit {
    front_end: Arc<FrontEnd>,
    pacer: Arc<Pacer>,
    sense: Sense,
    block: Vec<u8>,
}

impl Drop for CommunicationUnit {
    /// Ends the thread that asks for attention.
    fn drop(&mut self) {
        self.pacer.stop();
    }
}

impl ControlUnit for CommunicationUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn end(&mut self) {
        self.pacer.acknowledge();
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        match command.code {
            command::WRITE | command::WRITE_BREAK => {
                self.front_end.write(&data.take_all(LONGEST_BLOCK));
                UnitStatus::COMPLETE
            }
            command::READ => {
                self.front_end.read(&mut self.block);
                data.put(&self.block);
                // This status ends the channel program after each message.
                UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION
            }
            command::WRITE_BLOCK => {
                data.ignore_rest();
                UnitStatus::COMPLETE
            }
            code if command::WITHOUT_FUNCTION.contains(&code) => UnitStatus::COMPLETE,
            _ => self.sense.fail(Sense::COMMAND_REJECT),
        }
    }
}

/// The side for the operator.
struct CommunicationPanel {
    front_end: Arc<FrontEnd>,
    is_local: bool,
}

impl Panel for CommunicationPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::CommunicationLine
    }

    fn describe(&self) -> String {
        let counts = self.front_end.counts();
        let mut text = self.front_end.port().map_or(String::new(), |port| format!("port {port} "));
        if self.is_local {
            text += "3791 ";
        }
        if let Some(peer) = self.front_end.caller().and_then(|caller| caller.peer()) {
            text += &format!("client {peer} ");
        }
        text + &format!("reads {} writes {}", counts.reads, counts.writes)
    }
}
