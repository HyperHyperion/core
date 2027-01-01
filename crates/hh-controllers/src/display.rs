// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the 3270 displays and the 3287 printers, which have a connection through
//! a network.

use std::sync::Arc;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::terminal::data_stream::{
    HEADER, STRUCTURED_FIELD, end_position, from_position, is_address_order, set_address,
};
use hh_devices::terminal::{Terminal, TerminalKind};
use hh_devices::typewriter::{Input, LineLost};

use crate::arguments::Argument;
use crate::device::{identifier, type_number};
use crate::terminal::{self, TerminalPanel};
use crate::{ConfigurationError, Device, DeviceType, Environment};

/// The command codes of the channel.
mod command {
    /// Changes a part of the screen.
    pub const WRITE: u8 = 0x01;
    /// Reads all characters of the screen.
    pub const READ_BUFFER: u8 = 0x02;
    /// Erases the screen, and then writes.
    pub const ERASE_WRITE: u8 = 0x05;
    /// Reads the fields that the operator changed.
    pub const READ_MODIFIED: u8 = 0x06;
    /// Erases the screen, selects its alternative size, and then writes.
    pub const ERASE_WRITE_ALTERNATE: u8 = 0x0D;
    /// Erases the fields that the operator can change.
    pub const ERASE_UNPROTECTED: u8 = 0x0F;
    /// Writes structured fields.
    pub const WRITE_STRUCTURED: u8 = 0x11;
    /// Selects the terminal for a command that follows. There is a code for each group of
    /// commands.
    pub const SELECT: [u8; 5] = [0x0B, 0x1B, 0x2B, 0x3B, 0x4B];
}

/// The command codes of the terminal, which are different from the codes of the channel.
mod remote {
    pub const ERASE_UNPROTECTED: u8 = 0x6F;
    pub const ERASE_WRITE: u8 = 0xF5;
    pub const ERASE_WRITE_ALTERNATE: u8 = 0x7E;
    pub const READ_BUFFER: u8 = 0xF2;
    pub const READ_MODIFIED: u8 = 0xF6;
    pub const WRITE: u8 = 0xF1;
    pub const WRITE_STRUCTURED: u8 = 0xF3;
}

/// The largest number of bytes that one command can write.
const LARGEST_WRITE: usize = 0x1_0000;
/// The time after which a command that reads examines if it must stop.
const INPUT_INTERVAL: Duration = Duration::from_millis(20);

/// The displays and the printers.
pub(crate) struct DisplayType;

impl DeviceType for DisplayType {
    fn names(&self) -> &'static [&'static str] {
        &["3270", "3287"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        // A display identifies itself as a 3278 model 2.
        let (kind, device) = match type_number(name) {
            0x3270 => (TerminalKind::Display, (0x3278, 2)),
            number => (TerminalKind::Printer, (number, 1)),
        };
        let options = terminal::options(kind, true, Argument::all(arguments, 0))?;
        let terminal = terminal::connect(options, line, environment);
        Ok(Device {
            unit: Box::new(DisplayUnit {
                terminal: Arc::clone(&terminal),
                sense: Sense::new(1),
                identifier: identifier((0x3274, 0x1D), device),
                position: 0,
            }),
            panel: Box::new(TerminalPanel(terminal)),
        })
    }
}

/// The control unit of a display or a printer.
struct DisplayUnit {
    terminal: Arc<Terminal>,
    sense: Sense,
    identifier: [u8; 7],
    /// The position on the screen after the last command of the channel program. A command that
    /// does not contain a position starts here.
    position: u16,
}

impl DisplayUnit {
    /// Reports an error if the terminal has no client.
    fn examine(&mut self) -> Result<(), UnitStatus> {
        if self.terminal.is_connected() {
            return Ok(());
        }
        self.sense.fail(Sense::INTERVENTION_REQUIRED);
        // The command did not start. Thus the status contains neither channel end nor device
        // end.
        Err(UnitStatus::UNIT_CHECK)
    }

    /// Writes data of the program to the terminal.
    ///
    /// - `remote`: the command code of the terminal.
    /// - `is_chained`: the command is not the first one of the channel program.
    /// - `data`: the data of the command.
    fn write(
        &mut self,
        remote: u8,
        is_chained: bool,
        data: &mut Transfer<'_>,
    ) -> Result<(), LineLost> {
        let data = data.take_all(LARGEST_WRITE);
        let mut record = Vec::with_capacity(data.len() + 4);
        record.push(remote);
        // The first byte of the data controls the terminal, for example the keyboard.
        let (control, orders) = data.split_at(data.len().min(1));
        record.extend(control);
        if remote == remote::WRITE
            && is_chained
            && self.position != 0
            && !orders.first().is_some_and(|&order| is_address_order(order))
        {
            // The terminal would start at its cursor, and not at the last position.
            record.extend(set_address(self.position));
        }
        record.extend(orders);
        if remote != remote::WRITE_STRUCTURED {
            let start = if remote == remote::WRITE { self.position } else { 0 };
            self.position = end_position(start, orders);
        }
        self.terminal.send_record(&record)
    }

    /// Sends a command that reads, and waits for the answer. The answer is empty if the program
    /// stopped the operation.
    ///
    /// - `remote`: the command code of the terminal.
    /// - `data`: the data of the command.
    fn request(&self, remote: u8, data: &Transfer<'_>) -> Result<Vec<u8>, LineLost> {
        self.terminal.send_record(&[remote])?;
        loop {
            match self.terminal.wait_for_input(INPUT_INTERVAL)? {
                Some(Input::Data(answer)) => return Ok(answer),
                None if data.is_stopped() => return Ok(Vec::new()),
                Some(Input::Break) | None => {}
            }
        }
    }

    /// Reads data of the terminal from the last position.
    ///
    /// - `remote`: the command code of the terminal.
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn read(
        &mut self,
        remote: u8,
        command: &Command,
        data: &mut Transfer<'_>,
    ) -> Result<(), LineLost> {
        let waiting = self.terminal.take_input();
        let record = match waiting {
            // The operator already sent the fields.
            Some(Input::Data(record)) if remote == remote::READ_MODIFIED => record,
            _ => {
                let mut record = self.request(remote, data)?;
                if self.position != 0 && has_characters(&record) {
                    let rest = from_position(self.position, &record[HEADER..]);
                    record = [&record[..HEADER], rest].concat();
                }
                record
            }
        };
        let moved =
            if data.put(&record) { record.len() } else { record.len().min(command.count.into()) };
        if has_characters(&record[..moved]) {
            self.position = end_position(self.position, &record[HEADER..moved]);
        }
        Ok(())
    }
}

/// Returns true if the data of a terminal contain characters of the screen. Some keys send only
/// the code of the key, and the answers to structured fields have a different format.
///
/// - `record`: the data.
fn has_characters(record: &[u8]) -> bool {
    record.len() >= HEADER && record[0] != STRUCTURED_FIELD
}

impl ControlUnit for DisplayUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        matches!(code, code::NO_OPERATION | command::ERASE_UNPROTECTED)
            || command::SELECT.contains(&code)
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    fn begin(&mut self) {
        self.position = 0;
        self.terminal.begin_use();
    }

    fn end(&mut self) {
        // If the program did not read the input, the terminal sends it again when a command
        // asks for it.
        self.terminal.discard_input();
        self.terminal.end_use();
    }

    fn no_operation(&mut self) -> UnitStatus {
        self.position = 0;
        self.examine().err().unwrap_or(UnitStatus::COMPLETE)
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if let Err(status) = self.examine() {
            return status;
        }
        let is_chained = command.previous.is_some();
        let result = match command.code {
            command::WRITE => self.write(remote::WRITE, is_chained, data),
            command::ERASE_WRITE => self.write(remote::ERASE_WRITE, is_chained, data),
            command::ERASE_WRITE_ALTERNATE => {
                self.write(remote::ERASE_WRITE_ALTERNATE, is_chained, data)
            }
            command::WRITE_STRUCTURED if self.terminal.has_extended_attributes() => {
                self.position = 0;
                self.write(remote::WRITE_STRUCTURED, is_chained, data)
            }
            command::WRITE_STRUCTURED => return self.sense.fail(Sense::OPERATION_CHECK),
            command::ERASE_UNPROTECTED => {
                self.position = 0;
                self.terminal.send_record(&[remote::ERASE_UNPROTECTED])
            }
            command::READ_BUFFER => self.read(remote::READ_BUFFER, command, data),
            command::READ_MODIFIED => self.read(remote::READ_MODIFIED, command, data),
            code if command::SELECT.contains(&code) => {
                self.position = 0;
                Ok(())
            }
            _ => return self.sense.fail(Sense::COMMAND_REJECT),
        };
        match result {
            Ok(()) => UnitStatus::COMPLETE,
            Err(LineLost) => self.sense.fail(Sense::DATA_CHECK),
        }
    }
}
