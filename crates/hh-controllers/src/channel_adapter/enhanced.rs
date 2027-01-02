// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The adapter CTCE, which connects the program to a program in a different emulator.
//!
//! This adapter operates in the same way as the real one: each command of one program waits for
//! the correct command of the other program. Thus the programs can send all types of data, and
//! not only IP packets.

mod state;

use std::io;
use std::net::SocketAddrV4;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use hh_channel::{Command, ControlUnit, DeviceLine, Outcome, Sense, Transfer, UnitStatus};
use hh_devices::network::resolve;
use hh_devices::network::{HEADER_SIZE, LONGEST_MESSAGE, Link, LinkConfig, LinkUser, Message};

use self::state::{Answer, NOT_READY, Request, State};
use super::function::Function;
use crate::arguments::{Argument, host_error};
use crate::device::{Notice, identifier, lock};
use crate::{ConfigurationError, Device, DeviceClass, Environment, Panel};

/// The port of each side, if the configuration does not give a different one.
const USUAL_PORT: u16 = 3088;
/// The smallest value for the size of the buffer. It is also the usual value.
const SMALLEST_BUFFER: usize = 62552;
/// The number of bytes of the configuration data.
const CONFIGURATION_SIZE: u16 = 0x0080;
/// The time between two examinations if the program stopped the command.
const STOP_INTERVAL: Duration = Duration::from_millis(50);
/// The longest time in which the adapter tries to give a status to the program.
const PRESENT_LIMIT: Duration = Duration::from_secs(10);
/// The first and the longest time between two of these attempts.
const PRESENT_INTERVALS: (Duration, Duration) =
    (Duration::from_micros(10), Duration::from_millis(5));

/// The properties of an adapter.
#[derive(Debug, PartialEq, Eq)]
struct Options {
    /// The port of this side.
    port: u16,
    /// The name of the other computer, and its argument.
    host: String,
    /// The port of the other side.
    remote_port: u16,
    remote_device: Option<u16>,
    /// The size of the buffer for a message.
    buffer: usize,
    /// The smallest number of bytes in a message.
    smallest: usize,
    /// The time before the program gets the status "attention".
    delay: Duration,
    /// The adapter is a FICON adapter.
    is_ficon: bool,
}

impl Options {
    /// Reads the arguments: `[port] [[device]=]address [port] [buffer] [smallest]
    /// [ATTNDELAY milliseconds] [FICON]`.
    ///
    /// - `arguments`: the arguments.
    /// - `device`: the number of the device on this side.
    /// - `index`: the position of the device in its statement of the configuration.
    fn read(arguments: &[String], device: u16, index: u16) -> Result<Self, ConfigurationError> {
        let mut arguments: Vec<_> = Argument::all(arguments, 0).collect();
        let is_ficon = arguments.pop_if(|last| last.is("FICON")).is_some();
        let mut delay = Duration::ZERO;
        if let [.., name, value] = arguments[..]
            && name.is("ATTNDELAY")
        {
            delay = Duration::from_millis(value.number(value.text, |time: u64| time < 1000)?);
            arguments.truncate(arguments.len() - 2);
        }
        let mut arguments = arguments.into_iter().peekable();
        let port = |argument: Argument<'_>| {
            argument.number(argument.text, |port: u16| (1024..=65534).contains(&port))
        };
        let is_number =
            |argument: &Argument<'_>| argument.text.bytes().all(|digit| digit.is_ascii_digit());
        let local = arguments.next_if(is_number).map_or(Ok(USUAL_PORT), port)?;
        let address = arguments
            .next()
            .ok_or(ConfigurationError::Missing("the address of the other computer"))?;
        let (number, host) = match address.text.split_once('=') {
            Some((number, host)) => (Some(number), host),
            None => (None, address.text),
        };
        let remote_device = number
            .map(|number| {
                let wrong = || address.error("the device number is not correct");
                let number = match number {
                    "" => 0,
                    _ => u16::from_str_radix(number, 16).map_err(|_| wrong())?,
                };
                // A small number contains the bits that are different on the other side.
                if number < 0x100 {
                    return Ok(device ^ number);
                }
                number.checked_add(index).ok_or_else(wrong)
            })
            .transpose()?;
        let remote_port = match arguments.next() {
            Some(argument) => port(argument)?,
            None if remote_device.is_some() => USUAL_PORT,
            None => {
                return Err(ConfigurationError::Missing(
                    "the port or the device of the other side",
                ));
            }
        };
        let mut size = |smallest: usize, largest: usize| match arguments.next() {
            Some(it) => it.number(it.text, |size| (smallest..=largest).contains(&size)),
            None => Ok(smallest),
        };
        let buffer = size(SMALLEST_BUFFER, LONGEST_MESSAGE + 1)?;
        let smallest = size(HEADER_SIZE, buffer.min(LONGEST_MESSAGE))?;
        if let Some(argument) = arguments.next() {
            return Err(argument.unknown());
        }
        let host = host.to_owned();
        Ok(Self {
            port: local,
            host,
            remote_port,
            remote_device,
            buffer,
            smallest,
            delay,
            is_ficon,
        })
    }
}

/// Makes the device from its arguments.
///
/// - `arguments`: see [`Options::read`].
/// - `line`: the line that the device uses to ask for attention.
/// - `environment`: the properties of the machine that the devices use.
pub(super) fn create(
    arguments: &[String],
    line: &DeviceLine,
    environment: &Environment<'_>,
) -> Result<Device, ConfigurationError> {
    let location = environment.location;
    let options = Options::read(arguments, location.number, location.index)?;
    let name = format!("{}:{}", options.host, options.remote_port);
    let open = |remote| {
        environment.links.open(LinkConfig {
            port: options.port,
            remote,
            device: (location.set, location.number),
            remote_device: options.remote_device,
            smallest: options.smallest,
        })
    };
    let remote = resolve(&options.host, options.remote_port).map_err(host_error(&name))?;
    let link = open(remote).map_err(host_error(&format!("port {}", options.port)))?;
    let adapter = Arc::new(Adapter {
        // A FICON adapter starts in the extended mode.
        state: Mutex::new(State::new(options.is_ficon)),
        arrived: Condvar::new(),
        link,
        line: line.clone(),
        delay: options.delay,
        longest: options.buffer.min(LONGEST_MESSAGE) - HEADER_SIZE,
        configuration: configuration(location.number, options.remote_device.unwrap_or(0)),
        tell: environment.tell.clone(),
    });
    // The line must not keep the adapter, which has a reference to the line.
    let weak = Arc::downgrade(&adapter);
    line.on_reset(move || {
        if let Some(adapter) = weak.upgrade() {
            adapter.reset(&mut lock(&adapter.state));
        }
    });
    let user = Arc::downgrade(&adapter);
    adapter.link.start(user).map_err(host_error(&name))?;
    let identifier = if options.is_ficon {
        let mut identifier = identifier((0x3088, 0x1E), (0, 0)).to_vec();
        let [high, low] = CONFIGURATION_SIZE.to_be_bytes();
        // This is the command that reads the configuration data.
        identifier.extend([0, 0x40, 0xC4, high, low]);
        identifier
    } else {
        identifier((0x3088, 0x08), (0, 0x01)).to_vec()
    };
    let unit = EnhancedUnit { adapter: Arc::clone(&adapter), sense: Sense::new(2), identifier };
    let panel = EnhancedPanel { adapter, remote, options };
    Ok(Device { unit: Box::new(unit), panel: Box::new(panel) })
}

/// Makes the configuration data, which describe the two sides.
///
/// - `device`: the number of the device on this side.
/// - `remote`: the number of the device on the other side, or zero.
fn configuration(device: u16, remote: u16) -> Vec<u8> {
    let (device, remote) = (device as u8, remote as u8);
    /// Makes the description of a node.
    ///
    /// - `start`: the first four bytes.
    /// - `number`: the type of the node, in digits of the guest.
    /// - `serial`: the serial number.
    /// - `tag`: the last byte.
    fn node(start: [u8; 4], number: [u8; 6], serial: [u8; 5], tag: u8) -> Vec<u8> {
        let mut node = start.to_vec();
        node.extend(number);
        // The model is `CTC`, the manufacturer is `HRC`, and the plant is `ZZ`.
        node.extend([0xC3, 0xE3, 0xC3, 0xC8, 0xD9, 0xC3, 0xE9, 0xE9]);
        node.extend(serial);
        node.extend([0xF0; 7]);
        node.extend([0, tag]);
        node
    }
    const ADAPTER: [u8; 6] = [0xF0, 0xF0, 0xF3, 0xF0, 0xF8, 0xF8];
    const MACHINE: [u8; 6] = [0xF0, 0xF0, 0xF2, 0xF8, 0xF1, 0xF7];
    let this = [0xF0, device, 0xF0, remote, 0xC1];
    let other = [0xF0, remote, 0xF0, device, 0xC2];
    let mut data = node([0xC8, 1, 9, 0], ADAPTER, this, device);
    data.extend(node([0x40, 0, 0, 0], ADAPTER, other, remote));
    data.extend(node([0xE8, 1, 9, 0], MACHINE, [0xF0; 5], 0xE1));
    // This is the description of the interface.
    data.extend([0x80, 0, 0, 1]);
    data.resize(132, 0);
    data
}

/// An adapter. The channel, the program and the link use it at the same time.
struct Adapter {
    state: Mutex<State>,
    /// The state changed.
    arrived: Condvar,
    link: Link,
    line: DeviceLine,
    /// See [`Options`].
    delay: Duration,
    /// The largest number of bytes that a command can write.
    longest: usize,
    configuration: Vec<u8>,
    tell: Notice,
}

impl Adapter {
    /// Does a command of the program.
    ///
    /// - `command`: the command.
    /// - `data`: its data.
    /// - `identifier`: the answer to the command `SENSE ID`.
    fn perform(&self, command: &Command, data: &mut Transfer<'_>, identifier: &[u8]) -> UnitStatus {
        let mut state = lock(&self.state);
        // The code of the reset function is not a command of the program.
        let function = match state.function(command.code) {
            Function::Reset => Function::Unknown,
            function => function,
        };
        let needs_link = matches!(function, Function::WriteEndOfFile | Function::Write);
        if (needs_link || function.is_read()) && !self.link.is_connected() {
            state.sense = NOT_READY;
            return UnitStatus::FAILED;
        }
        let effect = state.start(command.code, function);
        let mut status = effect.status;
        let is_good = !status.intersects(UnitStatus::BUSY | UnitStatus::UNIT_CHECK);
        match function {
            _ if !is_good => {}
            Function::SenseState => {
                data.put(&[std::mem::take(&mut state.sense), 0]);
                return status;
            }
            Function::SenseIdentifier => _ = data.put(identifier),
            Function::ReadConfiguration => _ = data.put(&self.configuration),
            Function::SenseCommand => _ = data.put(&[state.other_command()]),
            _ => {}
        }
        if effect.sends {
            let block = match function {
                Function::Write => data.take_all(self.longest),
                _ => Vec::new(),
            };
            let count =
                if function == Function::Write { block.len() as u16 } else { command.count };
            if let Err(error) = self.link.send(state.message(count, &block)) {
                if error.kind() != io::ErrorKind::NotConnected {
                    (self.tell)(format!("cannot send data: {error}"));
                }
                state.lose();
                return if is_good { UnitStatus::FAILED } else { status };
            }
            let mut received = state.sent(&effect);
            if effect.waits {
                loop {
                    if let Some(answer) = state.answer.take() {
                        Answer { status, data: received } = answer;
                        break;
                    }
                    state = self
                        .arrived
                        .wait_timeout(state, STOP_INTERVAL)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                    if state.answer.is_none() && data.is_stopped() {
                        self.reset(&mut state);
                    }
                }
            }
            if function == Function::ReadBackward {
                // The first byte of the data goes to the highest address.
                received.reverse();
            }
            if function.is_read() && status == UnitStatus::COMPLETE {
                data.put(&received);
            }
        }
        if function.is_immediate() && status == UnitStatus::COMPLETE
            || status.contains(UnitStatus::UNIT_EXCEPTION)
        {
            data.ignore_rest();
        }
        state.sense &= NOT_READY;
        if state.other_is_absent()
            && (status.is_empty() || status == UnitStatus::BUSY || status == UnitStatus::UNIT_CHECK)
        {
            state.sense = NOT_READY;
            status |= UnitStatus::UNIT_CHECK;
        }
        status
    }

    /// Returns this side to its initial state, and tells the other side.
    ///
    /// - `state`: the state.
    fn reset(&self, state: &mut State) {
        let message = state.reset();
        // After an error, the link connects again. Then the other side starts again.
        let _ = self.link.send(message);
        self.arrived.notify_all();
    }

    /// Gives a status to the program when its device is idle.
    ///
    /// - `status`: the status.
    /// - `is_necessary`: returns false if the status has no more effect.
    fn present(&self, status: UnitStatus, is_necessary: impl Fn() -> bool) {
        let begin = Instant::now();
        let mut interval = PRESENT_INTERVALS.0;
        while is_necessary()
            && begin.elapsed() < PRESENT_LIMIT
            && self.line.present(status) == Outcome::Busy
        {
            thread::sleep(interval);
            interval = (interval * 2).min(PRESENT_INTERVALS.1);
        }
    }
}

impl LinkUser for Adapter {
    fn connect(&self, is_first: bool) {
        lock(&self.state).connect(is_first);
    }

    fn receive(&self, message: Message<'_>) {
        let request = lock(&self.state).receive(message);
        self.arrived.notify_all();
        match request {
            None => {}
            Some(Request::Ready) => {
                // A command that waits can only end after the next message.
                let is_necessary = || !lock(&self.state).waits();
                self.present(UnitStatus::DEVICE_END, is_necessary);
            }
            Some(Request::Attention) => {
                thread::sleep(self.delay);
                // The next command of the program can complete the command of the other side.
                let is_necessary = || lock(&self.state).needs_attention;
                self.present(UnitStatus::ATTENTION, is_necessary);
            }
        }
    }

    fn lose(&self) {
        lock(&self.state).lose();
        self.arrived.notify_all();
    }
}

/// The control unit of an adapter.
struct EnhancedUnit {
    adapter: Arc<Adapter>,
    /// A copy of the sense data for the channel.
    sense: Sense,
    identifier: Vec<u8>,
}

impl ControlUnit for EnhancedUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        Function::of(code, true).is_immediate()
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    /// Does nothing. The line of the device already did the reset.
    fn reset(&mut self) {}

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.perform(command, data)
    }

    // The other side must know most commands, and also those that other devices do alone.
    fn perform(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let status = self.adapter.perform(command, data, &self.identifier);
        self.sense.bytes_mut()[0] = lock(&self.adapter.state).sense;
        status
    }
}

/// The side for the operator.
struct EnhancedPanel {
    adapter: Arc<Adapter>,
    remote: SocketAddrV4,
    options: Options,
}

impl Panel for EnhancedPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::ChannelAdapter
    }

    fn describe(&self) -> String {
        let state = if self.adapter.link.is_connected() { "connected" } else { "not connected" };
        let kind = if self.options.is_ficon { " FICON" } else { "" };
        let device = match self.options.remote_device {
            Some(device) => format!("{device:04X}="),
            None => String::new(),
        };
        format!("CTCE{kind} {} {device}{} ({state})", self.options.port, self.remote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the arguments of the third device of a statement, whose number is 0E42.
    ///
    /// - `line`: the arguments.
    fn read(line: &str) -> Result<Options, ConfigurationError> {
        let arguments: Vec<_> = line.split(' ').map(str::to_owned).collect();
        Options::read(&arguments, 0x0E42, 2)
    }

    #[test]
    fn the_arguments_have_many_forms() {
        let options = read("30880 10.0.0.1 30881").unwrap();
        assert_eq!((options.port, options.remote_port), (30880, 30881));
        assert_eq!((options.remote_device, options.is_ficon), (None, false));
        assert_eq!((options.buffer, options.smallest), (62552, 16));
        for (device, number) in [("", 0x0E42), ("1", 0x0E43), ("F00", 0x0F02)] {
            let options = read(&format!("{device}=host")).unwrap();
            assert_eq!(options.remote_device, Some(number));
            assert_eq!((options.port, options.remote_port), (3088, 3088));
            assert_eq!(options.host, "host");
        }
        let options = read("=host 4000 65536 20 attndelay 200 ficon").unwrap();
        assert_eq!((options.buffer, options.smallest), (65536, 20));
        assert_eq!((options.delay, options.is_ficon), (Duration::from_millis(200), true));
    }

    #[test]
    fn incorrect_arguments_are_an_error() {
        for line in [
            "3088",
            "10.0.0.1",
            "80 10.0.0.1 3088",
            "x=10.0.0.1",
            "FFFF=10.0.0.1",
            "=10.0.0.1 3088 1500",
            "=10.0.0.1 3088 62552 16 1",
            "=10.0.0.1 ATTNDELAY 1000",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
