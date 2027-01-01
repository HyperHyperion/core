// SPDX-License-Identifier: QPL-1.0
// CON1052.C    (c)Copyright Jan Jaeger, 2004-2012
//              (C) and others 2013-2023
// Translated to Rust from con1052c.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the console typewriters 1052 and 3215. The operator uses them in the same
//! window as the commands of the emulator.

use std::sync::Arc;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Outcome, Sense, Transfer, UnitStatus, code};
use hh_devices::typewriter::Typewriter;

use crate::arguments::Argument;
use crate::device::{description, identifier, type_number};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel, PanelError};

/// The command codes.
mod command {
    /// Prints text, and stays on the same line.
    pub const WRITE: u8 = 0x01;
    /// Prints text, and goes to the next line.
    pub const WRITE_LINE: u8 = 0x09;
    /// Reads a line from the keyboard.
    pub const READ: u8 = 0x0A;
    /// Makes a sound.
    pub const ALARM: u8 = 0x0B;
}

/// The longest text that one command can print.
const LONGEST_TEXT: usize = 150;
/// The time after which a command that reads examines the keyboard again.
const INPUT_INTERVAL: Duration = Duration::from_millis(20);

/// The types of console typewriters.
pub(crate) struct TypewriterType;

impl DeviceType for TypewriterType {
    fn names(&self) -> &'static [&'static str] {
        &["1052-C", "3215-C"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let (mut prompts, mut prefix) = (true, None);
        for argument in Argument::all(arguments, 0) {
            if argument.text.eq_ignore_ascii_case("noprompt") {
                prompts = false;
            } else {
                prefix = Some(argument.text.to_owned());
            }
        }
        let number = type_number(name);
        let station = (environment.station)();
        let typewriter = Arc::new(Typewriter::new(station, prompts, environment.page));
        Ok(Device {
            unit: Box::new(TypewriterUnit {
                typewriter: Arc::clone(&typewriter),
                sense: Sense::new(1),
                identifier: identifier((number, 0), (number, 0)),
            }),
            panel: Box::new(TypewriterPanel { typewriter, line: line.clone(), prefix, prompts }),
        })
    }
}

/// The side for the operator.
struct TypewriterPanel {
    typewriter: Arc<Typewriter>,
    line: DeviceLine,
    prefix: Option<String>,
    prompts: bool,
}

impl Panel for TypewriterPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::Console
    }

    fn describe(&self) -> String {
        description("*syscons", &[("prompt", self.prompts), ("noprompt", !self.prompts)])
    }

    fn command_prefix(&self) -> Option<&str> {
        self.prefix.as_deref()
    }

    fn enter(&self, line: &str) -> Result<(), PanelError> {
        if self.typewriter.enter(line) && self.line.present(UnitStatus::ATTENTION) == Outcome::Busy
        {
            return Err(PanelError::Busy);
        }
        Ok(())
    }
}

/// The control unit of a console typewriter.
struct TypewriterUnit {
    typewriter: Arc<Typewriter>,
    sense: Sense,
    identifier: [u8; 7],
}

impl TypewriterUnit {
    /// Waits for a line of the operator. The result is `None` if the program stopped the
    /// operation.
    ///
    /// - `data`: the data of the command.
    fn wait_for_line(&self, data: &Transfer<'_>) -> Option<Vec<u8>> {
        self.typewriter.begin_input();
        let line = loop {
            let line = self.typewriter.take_line();
            if line.is_some() || data.wait(INPUT_INTERVAL) {
                break line;
            }
        };
        self.typewriter.end_input();
        line
    }
}

impl ControlUnit for TypewriterUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        matches!(code, code::NO_OPERATION | command::ALARM)
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        match command.code {
            command::WRITE | command::WRITE_LINE => {
                let mut text = [0; LONGEST_TEXT];
                let count = data.take(&mut text);
                self.typewriter.print(&mut text[..count]);
            }
            command::READ => {
                if let Some(line) = self.wait_for_line(data) {
                    data.put(&line);
                }
            }
            command::ALARM => self.typewriter.ring(),
            _ => return self.sense.fail(Sense::COMMAND_REJECT),
        }
        UnitStatus::COMPLETE
    }
}
