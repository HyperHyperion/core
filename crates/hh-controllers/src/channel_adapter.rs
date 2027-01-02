// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// CTC_CTCI.C   (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright James A. Pierson, 2002-2009
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright Fritz Elfert, 2001-2009
// Translated to Rust from ctcadpt.c and ctc_ctci.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The channel-to-channel adapters.
//!
//! The adapter type CTCI connects the program to the network of the host, and CTCT connects it
//! to a different emulator. The two types move only IP packets, and the program sends the same
//! blocks to them. Thus [`Packets`] reads the blocks, and each type implements [`PacketLink`].
//!
//! The adapter type LCS connects the program to a network with Ethernet frames. It has the same
//! commands, but different blocks. Thus [`AdapterUnit`] does the commands of all these types, and
//! [`Link`] is the side that is different.
//!
//! The module [`enhanced`] contains the type CTCE, which operates in the same way as a real
//! adapter.

mod attention;
mod enhanced;
mod function;
mod host;
mod lan;
mod node;
mod pair;

use std::io;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::network::block::{self, Contents};
use hh_text::CodePage;

use self::function::Function;
use crate::device::{Notice, identifier};
use crate::{ConfigurationError, Device, DeviceType, Environment};

/// The longest block that the program can send.
const LONGEST_BLOCK: usize = 0xFFFF;

/// The time between two examinations if the program stopped the command.
const STOP_INTERVAL: Duration = Duration::from_millis(50);

/// The types of channel-to-channel adapters.
pub(crate) struct ChannelAdapterType;

/// The name of the adapter to the network of the host.
const HOST: &str = "CTCI";
/// The name of the adapter to a different emulator.
const PAIR: &str = "CTCT";
/// The name of the adapter to a different emulator that operates as the real one.
const ENHANCED: &str = "CTCE";
/// The name of the adapter to a network with Ethernet frames.
const LAN: &str = "LCS";
/// The names of all adapters.
const NAMES: [&str; 4] = [HOST, PAIR, ENHANCED, LAN];
/// The number of the real device. The first argument is then the name of the type.
const REAL: &str = "3088";

impl DeviceType for ChannelAdapterType {
    fn names(&self) -> &'static [&'static str] {
        &[HOST, PAIR, ENHANCED, LAN, REAL]
    }

    fn create(
        &self,
        mut name: &'static str,
        mut arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        if name == REAL {
            let first =
                arguments.first().ok_or(ConfigurationError::Missing("the type of the adapter"))?;
            let known = NAMES.into_iter().find(|known| first.eq_ignore_ascii_case(known));
            name = known.ok_or_else(|| ConfigurationError::UnknownType(first.clone()))?;
            arguments = &arguments[1..];
        }
        match name {
            HOST => host::create(arguments, environment),
            ENHANCED => enhanced::create(arguments, line, environment),
            LAN => lan::create(arguments, line, environment),
            _ => pair::create(arguments, environment),
        }
    }
}

/// The reason why an adapter cannot do a command.
struct Failure {
    /// The first sense byte.
    sense: u8,
    /// The text for the operator.
    text: String,
}

impl Failure {
    /// Makes a failure from an error.
    ///
    /// - `sense`: the first sense byte.
    /// - `error`: the error.
    fn new(sense: u8, error: impl ToString) -> Self {
        Self { sense, text: error.to_string() }
    }
}

/// The side of an adapter that is not the channel.
trait Link: Send {
    /// The number of sense bytes.
    const SENSE_LENGTH: usize;
    /// The model of the control unit.
    const MODEL: u8;

    /// Returns true if the program can send and receive.
    fn is_ready(&self) -> bool {
        true
    }

    /// Prepares the adapter for a channel program.
    fn begin(&mut self) {}

    /// Releases the adapter after a channel program.
    fn end(&mut self) {}

    /// Tells the adapter about a command before the adapter does it. Some commands have an effect
    /// on the next ones.
    ///
    /// - `function`: what the command does.
    fn control(&mut self, _function: Function) {}

    /// Sends the contents of a block.
    ///
    /// - `block`: the block, which is not empty.
    /// - `data`: the data of the command. The adapter can use them to find if the program
    ///   stopped the command.
    fn write(&mut self, block: &mut [u8], data: &Transfer<'_>) -> Result<(), Failure>;

    /// Waits for data, and gives one block to the program. The result is an error of the host,
    /// or the status of the device.
    ///
    /// - `data`: the data of the command.
    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus>;
}

/// The side of an adapter that moves IP packets.
trait PacketLink: Send {
    /// Returns true if the program can send and receive.
    fn is_ready(&self) -> bool {
        true
    }

    /// Sends one packet.
    ///
    /// - `packet`: the packet.
    fn send(&mut self, packet: &[u8]) -> io::Result<()>;

    /// See [`Link::receive`].
    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus>;
}

/// An adapter that moves IP packets.
struct Packets<L> {
    link: L,
    tell: Notice,
    page: &'static CodePage,
}

impl<L> Packets<L> {
    /// Makes an adapter.
    ///
    /// - `link`: the side that sends and receives the packets.
    /// - `environment`: the properties of the machine that the devices use.
    fn new(link: L, environment: &Environment<'_>) -> Self {
        Self { link, tell: environment.tell.clone(), page: environment.page }
    }
}

impl<L: PacketLink> Link for Packets<L> {
    const SENSE_LENGTH: usize = 1;
    const MODEL: u8 = 0x08;

    fn is_ready(&self) -> bool {
        self.link.is_ready()
    }

    fn write(&mut self, block: &mut [u8], _: &Transfer<'_>) -> Result<(), Failure> {
        let incorrect = |error| Failure::new(Sense::DATA_CHECK, error);
        match block::examine(block).map_err(incorrect)? {
            Contents::Packets(packets) => {
                for packet in packets {
                    self.link.send(packet.map_err(incorrect)?).map_err(|error| {
                        Failure::new(Sense::EQUIPMENT_CHECK, format!("cannot send data: {error}"))
                    })?;
                }
            }
            Contents::Message(text, number) => {
                let mut text = text.to_vec();
                self.page.decode(&mut text);
                let text = String::from_utf8_lossy(&text);
                (self.tell)(format!("the program sent {:?} {number:08X}", text.trim_end()));
            }
            Contents::Nothing => {}
        }
        Ok(())
    }

    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus> {
        self.link.receive(data)
    }
}

/// The control unit of an adapter.
struct AdapterUnit<L> {
    link: L,
    sense: Sense,
    identifier: [u8; 7],
    is_extended: bool,
    tell: Notice,
}

impl<L: Link> AdapterUnit<L> {
    /// Makes a control unit.
    ///
    /// - `link`: the side that is not the channel.
    /// - `is_extended`: the adapter starts in the extended mode.
    /// - `environment`: the properties of the machine that the devices use.
    fn new(link: L, is_extended: bool, environment: &Environment<'_>) -> Self {
        Self {
            link,
            sense: Sense::new(L::SENSE_LENGTH),
            identifier: identifier((0x3088, L::MODEL), (0x3088, 0x01)),
            is_extended,
            tell: environment.tell.clone(),
        }
    }

    /// Tells the operator about an error, and returns the status for the program.
    ///
    /// - `failure`: the error.
    fn fail(&mut self, failure: Failure) -> UnitStatus {
        (self.tell)(failure.text);
        self.sense.fail(failure.sense)
    }

    /// Sends the contents of a block.
    ///
    /// - `data`: the data of the command.
    fn write(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        let mut block = data.take_all(LONGEST_BLOCK);
        if block.is_empty() {
            return UnitStatus::COMPLETE;
        }
        match self.link.write(&mut block, data) {
            Ok(()) => UnitStatus::COMPLETE,
            Err(failure) => self.fail(failure),
        }
    }

    /// Changes the mode.
    ///
    /// - `is_extended`: use the extended mode.
    /// - `data`: the data of the command.
    fn change_mode(&mut self, is_extended: bool, data: &mut Transfer<'_>) -> UnitStatus {
        if !is_extended && !self.is_extended {
            return self.sense.fail(Sense::COMMAND_REJECT);
        }
        self.is_extended = is_extended;
        data.ignore_rest();
        UnitStatus::COMPLETE
    }
}

impl<L: Link> ControlUnit for AdapterUnit<L> {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        matches!(code, code::NO_OPERATION | 0xC3 | 0xE3)
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    fn begin(&mut self) {
        self.link.begin();
    }

    fn end(&mut self) {
        self.link.end();
    }

    fn read_sense(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        // The basic mode does not have this command.
        if !self.is_extended {
            return self.sense.fail(Sense::COMMAND_REJECT);
        }
        data.put(self.sense.bytes());
        self.sense.clear();
        UnitStatus::COMPLETE
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let function = Function::of(command.code, self.is_extended);
        if (function.is_read() || function == Function::Write) && !self.link.is_ready() {
            return self.sense.fail(Sense::INTERVENTION_REQUIRED);
        }
        self.link.control(function);
        match function {
            Function::Write => self.write(data),
            Function::Read | Function::ReadBackward => {
                self.link.receive(data).unwrap_or_else(|error| {
                    let text = format!("cannot receive data: {error}");
                    self.fail(Failure::new(Sense::EQUIPMENT_CHECK, text))
                })
            }
            Function::BasicMode => self.change_mode(false, data),
            Function::ExtendedMode => self.change_mode(true, data),
            // These commands have no function here, but the program can use them.
            Function::Prepare
            | Function::Control
            | Function::WriteEndOfFile
            | Function::SenseCommand
            | Function::NoOperation => UnitStatus::COMPLETE,
            _ => self.sense.fail(Sense::COMMAND_REJECT),
        }
    }
}
