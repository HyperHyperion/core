// SPDX-License-Identifier: QPL-1.0
// CARDRDR.C    (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from cardrdr.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the card readers 1442, 2501 and 3505.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_devices::card_reader::{CardFormat, CardReader, CardReaderError, CardReaderOptions};
use hh_host::socket::{Flow, SocketServer};

use crate::arguments::{Argument, host_error};
use crate::device::{description, identifier, lock, ready_signal, type_number};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel};

/// Reads a card. The command bits for the stacker have no effect.
const READ: u8 = 0x02;
/// The bits of a command that do not select the stacker.
const READ_MASK: u8 = 0x17;
/// Moves a card to a stacker, but does not read it.
const FEED: u8 = 0x23;
/// The bits of a command that do not select the stacker.
const FEED_MASK: u8 = 0x37;

/// The second sense byte: the program can try again after the operator filled the reader.
const RETRY_AFTER_INTERVENTION: u8 = 0x10;

/// The number of sense bytes. The operating system DOS/VS expects this number for a 3505.
const SENSE_LENGTH: usize = 4;

/// The types of card readers.
pub(crate) struct CardReaderType;

impl DeviceType for CardReaderType {
    fn names(&self) -> &'static [&'static str] {
        &["1442", "2501", "3505"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let mut options = CardReaderOptions::default();
        let (mut is_socket, mut reports_end) = (false, false);
        // A star or no argument makes an empty card reader.
        let medium = arguments.first().filter(|name| *name != "*" && !name.is_empty());
        let mut files = Vec::from_iter(medium.map(PathBuf::from));
        let mut has_format = None;
        for argument in Argument::all(arguments, 1) {
            match argument.text.to_ascii_lowercase().as_str() {
                "sockdev" => is_socket = true,
                "multifile" => options.joins_files = true,
                "eof" => reports_end = true,
                "intrq" => reports_end = false,
                "trunc" => options.truncates = true,
                "autopad" => options.pads = true,
                format @ ("ascii" | "ebcdic") => {
                    let format =
                        if format == "ascii" { CardFormat::Text } else { CardFormat::Binary };
                    if has_format.replace(format).is_some_and(|old| old != format) {
                        return Err(ConfigurationError::Conflict("ascii", "ebcdic"));
                    }
                    options.format = format;
                }
                _ if fs::metadata(argument.text).is_ok() => files.push(argument.text.into()),
                _ => return Err(argument.error("it is not an option or a file")),
            }
        }
        let joins_files = options.joins_files;
        let reader = if is_socket {
            let address = medium.ok_or(ConfigurationError::Missing("the address"))?;
            if files.len() > 1 {
                return Err(ConfigurationError::Conflict("sockdev", "more than one file"));
            }
            let server = SocketServer::bind(address, Flow::FromClient, ready_signal(line))
                .map_err(host_error(address))?;
            CardReader::from_socket(server, options, environment.page)
        } else {
            if let Some(name) = medium {
                fs::metadata(name).map_err(host_error(name))?;
            }
            CardReader::new(files, options, environment.page)
        };
        let number = type_number(name);
        let control_unit = if name == "1442" { 0x2821 } else { number };
        let medium = medium.map_or("*", String::as_str);
        let shown = [
            ("sockdev", is_socket),
            ("multifile", joins_files),
            ("ascii", has_format == Some(CardFormat::Text)),
            ("ebcdic", has_format == Some(CardFormat::Binary)),
            ("eof", reports_end),
            ("intrq", !reports_end),
        ];
        let reader = Arc::new(Mutex::new(reader));
        Ok(Device {
            unit: Box::new(CardReaderUnit {
                reader: Arc::clone(&reader),
                sense: Sense::new(SENSE_LENGTH),
                identifier: identifier((control_unit, 1), (number, 1)),
                is_identified: environment.identifies_old_devices,
                reports_end,
            }),
            panel: Box::new(CardReaderPanel { reader, description: description(medium, &shown) }),
        })
    }
}

/// The side for the operator.
struct CardReaderPanel {
    reader: Arc<Mutex<CardReader>>,
    description: String,
}

impl Panel for CardReaderPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::CardReader
    }

    fn describe(&self) -> String {
        let is_empty = !lock(&self.reader).is_loaded();
        description(&self.description, &[("(empty)", is_empty)])
    }
}

/// The control unit of a card reader.
struct CardReaderUnit {
    reader: Arc<Mutex<CardReader>>,
    sense: Sense,
    identifier: [u8; 7],
    /// The command `SENSE ID` is available.
    is_identified: bool,
    /// Report the end of a file with a unit exception. If this is false, the program gets an
    /// error that tells it to wait for the operator.
    reports_end: bool,
}

impl CardReaderUnit {
    /// Returns the status for an error of the reader.
    ///
    /// - `error`: the error.
    fn fail(&mut self, error: CardReaderError) -> UnitStatus {
        match error {
            CardReaderError::Empty if self.reports_end => {
                UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION
            }
            CardReaderError::Empty => {
                let status = self.sense.fail(Sense::INTERVENTION_REQUIRED);
                self.sense.bytes_mut()[1] = RETRY_AFTER_INTERVENTION;
                status
            }
            CardReaderError::TooLong => self.sense.fail(Sense::DATA_CHECK),
            CardReaderError::Failed => self.sense.fail(Sense::EQUIPMENT_CHECK),
            // The program stopped the operation. Thus it does not get the status.
            CardReaderError::Waiting => UnitStatus::COMPLETE,
        }
    }

    /// Reads a card.
    ///
    /// - `data`: the data of the command.
    fn read(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        loop {
            let card = lock(&self.reader).read();
            match card {
                Ok(card) => {
                    data.put(&card);
                    return UnitStatus::COMPLETE;
                }
                Err(CardReaderError::Waiting) if !data.is_stopped() => {}
                Err(error) => return self.fail(error),
            }
        }
    }
}

impl ControlUnit for CardReaderUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        if self.is_identified { &self.identifier } else { &[] }
    }

    fn no_operation(&mut self) -> UnitStatus {
        let ready = lock(&self.reader).prepare();
        ready.map_or_else(|error| self.fail(error), |()| UnitStatus::COMPLETE)
    }

    fn read_sense(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        // A program can use this command without an error before it, to find if the reader has
        // cards.
        if self.sense.bytes()[0] == 0 && !lock(&self.reader).is_loaded() {
            self.sense.fail(Sense::INTERVENTION_REQUIRED);
            self.sense.bytes_mut()[1] = RETRY_AFTER_INTERVENTION;
        }
        data.put(self.sense.bytes());
        self.sense.clear();
        UnitStatus::COMPLETE
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let ready = self.no_operation();
        if ready != UnitStatus::COMPLETE {
            return ready;
        }
        match command.code {
            code if code & READ_MASK == READ => self.read(data),
            code if code & FEED_MASK == FEED => {
                data.ignore_rest();
                UnitStatus::COMPLETE
            }
            _ => self.sense.fail(Sense::COMMAND_REJECT),
        }
    }
}
