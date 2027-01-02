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

//! The channel-to-channel adapters that move IP packets.
//!
//! The adapter type CTCI connects the program to the network of the host, and CTCT connects it
//! to a different emulator. The two types have the same commands, and the program sends the same
//! blocks to them. Thus [`AdapterUnit`] does the commands, and each type implements [`Link`].

mod host;
mod pair;

use std::io;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::network::block::{self, Contents};
use hh_text::CodePage;

use crate::device::{Notice, identifier};
use crate::{ConfigurationError, Device, DeviceType, Environment};

/// The longest block that the program can send.
const LONGEST_BLOCK: usize = 0xFFFF;

/// The types of channel-to-channel adapters.
pub(crate) struct ChannelAdapterType;

/// The name of the adapter to the network of the host.
const HOST: &str = "CTCI";
/// The name of the adapter to a different emulator.
const PAIR: &str = "CTCT";
/// The number of the real device. The first argument is then the name of the type.
const REAL: &str = "3088";

impl DeviceType for ChannelAdapterType {
    fn names(&self) -> &'static [&'static str] {
        &[HOST, PAIR, REAL]
    }

    fn create(
        &self,
        mut name: &'static str,
        mut arguments: &[String],
        _line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        if name == REAL {
            let first =
                arguments.first().ok_or(ConfigurationError::Missing("the type of the adapter"))?;
            let known = [HOST, PAIR].into_iter().find(|known| first.eq_ignore_ascii_case(known));
            name = known.ok_or_else(|| ConfigurationError::UnknownType(first.clone()))?;
            arguments = &arguments[1..];
        }
        match name {
            HOST => host::create(arguments, environment),
            _ => pair::create(arguments, environment),
        }
    }
}

/// The side of an adapter that is not the channel.
trait Link: Send {
    /// Returns true if the program can send and receive.
    fn is_ready(&self) -> bool;

    /// Sends one packet.
    ///
    /// - `packet`: the packet.
    fn send(&mut self, packet: &[u8]) -> io::Result<()>;

    /// Waits for data, and gives one block to the program. The result is an error of the host,
    /// or the status of the device.
    ///
    /// - `data`: the data of the command.
    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus>;
}

/// What a command does. Many command codes have the same function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Function {
    Write,
    Read,
    /// The command has no function here, but the program can use it.
    Nothing,
    BasicMode,
    ExtendedMode,
    Unknown,
}

impl Function {
    /// Returns the function of a command code.
    ///
    /// - `code`: the code.
    /// - `is_extended`: the adapter is in the extended mode.
    fn of(code: u8, is_extended: bool) -> Self {
        match code {
            0xC3 => Self::ExtendedMode,
            0xE3 => Self::Nothing,
            _ if code & 0x07 == 0x07 => Self::Nothing,
            _ if code & 0x03 == 0x02 || code & 0x0F == 0x0C => Self::Read,
            // The command to write the end of a file has no data.
            _ if code & 0x83 == 0x81 && is_extended => Self::Nothing,
            _ if code & 0x03 == 0x01 => Self::Write,
            // These are `SENSE COMMAND BYTE` and commands that do nothing.
            _ if code & 0x1F == 0x14 || code & 0x47 == 0x03 => Self::Nothing,
            _ if code & 0xC7 == 0x43 => Self::BasicMode,
            _ => Self::Unknown,
        }
    }
}

/// The control unit of an adapter.
struct AdapterUnit<L> {
    link: L,
    sense: Sense,
    identifier: [u8; 7],
    is_extended: bool,
    tell: Notice,
    page: &'static CodePage,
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
            sense: Sense::new(1),
            identifier: identifier((0x3088, 0x08), (0x3088, 0x01)),
            is_extended,
            tell: environment.tell.clone(),
            page: environment.page,
        }
    }

    /// Tells the operator about an error, and returns the status for the program.
    ///
    /// - `sense`: the first sense byte.
    /// - `text`: the error.
    fn fail(&mut self, sense: u8, text: &str) -> UnitStatus {
        (self.tell)(text.to_owned());
        self.sense.fail(sense)
    }

    /// Sends the packets of a block.
    ///
    /// - `data`: the data of the command.
    fn write(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        let block = data.take_all(LONGEST_BLOCK);
        if block.is_empty() {
            return UnitStatus::COMPLETE;
        }
        let packets = match block::examine(&block) {
            Ok(Contents::Packets(packets)) => packets,
            Ok(Contents::Message(text, number)) => {
                let mut text = text.to_vec();
                self.page.decode(&mut text);
                let text = String::from_utf8_lossy(&text);
                (self.tell)(format!("the program sent {:?} {number:08X}", text.trim_end()));
                return UnitStatus::COMPLETE;
            }
            Ok(Contents::Nothing) => return UnitStatus::COMPLETE,
            Err(error) => return self.fail(Sense::DATA_CHECK, &error.to_string()),
        };
        for packet in packets {
            let sent = match packet {
                Ok(packet) => self.link.send(packet),
                Err(error) => return self.fail(Sense::DATA_CHECK, &error.to_string()),
            };
            if let Err(error) = sent {
                return self.fail(Sense::EQUIPMENT_CHECK, &format!("cannot send data: {error}"));
            }
        }
        UnitStatus::COMPLETE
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
        if matches!(function, Function::Read | Function::Write) && !self.link.is_ready() {
            return self.sense.fail(Sense::INTERVENTION_REQUIRED);
        }
        match function {
            Function::Write => self.write(data),
            Function::Read => self.link.receive(data).unwrap_or_else(|error| {
                self.fail(Sense::EQUIPMENT_CHECK, &format!("cannot receive data: {error}"))
            }),
            Function::Nothing => UnitStatus::COMPLETE,
            Function::BasicMode => self.change_mode(false, data),
            Function::ExtendedMode => self.change_mode(true, data),
            Function::Unknown => self.sense.fail(Sense::COMMAND_REJECT),
        }
    }
}
