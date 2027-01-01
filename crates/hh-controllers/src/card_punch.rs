// SPDX-License-Identifier: QPL-1.0
// CARDPCH.C    (C) Copyright Roger Bowler, 1999-2010
// Translated to Rust from cardpch.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the card punch 3525.

use std::path::Path;
use std::sync::{Arc, Mutex};

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_devices::CARD_COLUMNS;
use hh_devices::card_punch::{CardPunch, PunchFormat};
use hh_devices::output::{Output, OutputError};

use crate::arguments::{Argument, host_error};
use crate::device::{description, identifier, lock, ready_signal, start};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel, PanelError};

/// The commands that punch a card. They select different stackers.
const WRITE: [u8; 3] = [0x01, 0x41, 0x81];

/// The type of the card punches.
pub(crate) struct CardPunchType;

impl DeviceType for CardPunchType {
    fn names(&self) -> &'static [&'static str] {
        &["3525"]
    }

    fn create(
        &self,
        _name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let medium = arguments.first().ok_or(ConfigurationError::Missing("the file"))?;
        let (mut appends, mut is_text, mut is_socket) = (false, false, false);
        let mut has_carriage_return = false;
        for argument in Argument::all(arguments, 1) {
            match argument.text.to_ascii_lowercase().as_str() {
                "append" | "noclear" => appends = true,
                "ascii" => is_text = true,
                "ebcdic" => is_text = false,
                "crlf" => has_carriage_return = true,
                "sockdev" => is_socket = true,
                _ => return Err(argument.unknown()),
            }
        }
        if is_socket && has_carriage_return {
            return Err(ConfigurationError::Conflict("sockdev", "crlf"));
        }
        if is_socket && appends {
            return Err(ConfigurationError::Conflict("sockdev", "append"));
        }
        let output = if is_socket {
            Output::socket(medium, ready_signal(line))
        } else {
            Output::file(Path::new(medium), appends)
        };
        let format =
            if is_text { PunchFormat::Text { has_carriage_return } } else { PunchFormat::Binary };
        let punch = CardPunch::new(output.map_err(host_error(medium))?, format, environment.page);
        let shown = [
            ("ascii", is_text),
            ("ebcdic", !is_text),
            ("sockdev", is_socket),
            ("crlf", is_text && has_carriage_return),
            ("append", appends),
        ];
        let punch = Arc::new(Mutex::new(punch));
        let unit = CardPunchUnit {
            punch: Arc::clone(&punch),
            sense: Sense::new(1),
            identifier: identifier((0x3505, 1), (0x3525, 1)),
        };
        let description = description(medium, &shown);
        let panel = CardPunchPanel { punch, line: line.clone(), description };
        Ok(Device { unit: Box::new(unit), panel: Box::new(panel) })
    }
}

/// The side for the operator.
struct CardPunchPanel {
    punch: Arc<Mutex<CardPunch>>,
    line: DeviceLine,
    description: String,
}

impl Panel for CardPunchPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::CardPunch
    }

    fn describe(&self) -> String {
        description(&self.description, &[("(stopped)", lock(&self.punch).is_stopped)])
    }

    fn start(&self) -> Result<(), PanelError> {
        start(&mut lock(&self.punch).is_stopped, &self.line)
    }

    fn stop(&self) -> Result<(), PanelError> {
        lock(&self.punch).is_stopped = true;
        Ok(())
    }
}

/// The control unit of a card punch.
struct CardPunchUnit {
    punch: Arc<Mutex<CardPunch>>,
    sense: Sense,
    identifier: [u8; 7],
}

impl ControlUnit for CardPunchUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    fn no_operation(&mut self) -> UnitStatus {
        if lock(&self.punch).is_stopped {
            self.sense.fail(Sense::INTERVENTION_REQUIRED)
        } else {
            UnitStatus::COMPLETE
        }
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        let ready = self.no_operation();
        if ready != UnitStatus::COMPLETE {
            return ready;
        }
        if !WRITE.contains(&command.code) {
            return self.sense.fail(Sense::COMMAND_REJECT);
        }
        let mut card = [0; CARD_COLUMNS];
        let count = data.take(&mut card);
        let punched = lock(&self.punch).punch(&card[..count]);
        match punched {
            Ok(()) => UnitStatus::COMPLETE,
            Err(OutputError::NotReady) => self.sense.fail(Sense::INTERVENTION_REQUIRED),
            Err(OutputError::Failed) => self.sense.fail(Sense::EQUIPMENT_CHECK),
        }
    }
}
