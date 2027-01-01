// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// CON1052.C    (c)Copyright Jan Jaeger, 2004-2012
//              (C) and others 2013-2023
// Translated to Rust from console.c and con1052c.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the console typewriters 1052 and 3215. The operator uses them in the
//! window of the emulator, or through a network.

use std::sync::Arc;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Outcome, Sense, Transfer, UnitStatus, code};
use hh_devices::terminal::TerminalKind;
use hh_devices::typewriter::{Input, LineLost, Typewriter, WindowTypewriter};

use crate::arguments::Argument;
use crate::device::{description, identifier, type_number};
use crate::terminal::{self, TerminalPanel};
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
/// The time after which a command that reads examines if it must stop.
const INPUT_INTERVAL: Duration = Duration::from_millis(20);
/// The argument that removes the message for the operator.
const NO_PROMPT: &str = "noprompt";

/// The console typewriters in the window of the emulator.
pub(crate) struct WindowTypewriterType;

impl DeviceType for WindowTypewriterType {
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
            if argument.is(NO_PROMPT) {
                prompts = false;
            } else {
                prefix = Some(argument.text.to_owned());
            }
        }
        let station = (environment.station)();
        let typewriter = Arc::new(WindowTypewriter::new(station, prompts, environment.page));
        Ok(Device {
            unit: TypewriterUnit::create(name, typewriter.clone()),
            panel: Box::new(WindowPanel { typewriter, line: line.clone(), prefix, prompts }),
        })
    }
}

/// The console typewriters that have a connection through a network.
pub(crate) struct TerminalTypewriterType;

impl DeviceType for TerminalTypewriterType {
    fn names(&self) -> &'static [&'static str] {
        &["1052", "3215"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let prompts = !arguments.first().is_some_and(|text| text.eq_ignore_ascii_case(NO_PROMPT));
        let arguments = Argument::all(arguments, usize::from(!prompts));
        let options = terminal::options(TerminalKind::Typewriter, prompts, arguments)?;
        let terminal = terminal::connect(options, line, environment);
        Ok(Device {
            unit: TypewriterUnit::create(name, terminal.clone()),
            panel: Box::new(TerminalPanel(terminal)),
        })
    }
}

/// The side for the operator of a typewriter in the window of the emulator.
struct WindowPanel {
    typewriter: Arc<WindowTypewriter>,
    line: DeviceLine,
    prefix: Option<String>,
    prompts: bool,
}

impl Panel for WindowPanel {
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
    typewriter: Arc<dyn Typewriter>,
    sense: Sense,
    identifier: [u8; 7],
}

impl TypewriterUnit {
    /// Makes a control unit.
    ///
    /// - `name`: the name of the device type.
    /// - `typewriter`: the typewriter.
    fn create(name: &str, typewriter: Arc<dyn Typewriter>) -> Box<dyn ControlUnit> {
        let number = type_number(name);
        let identifier = identifier((number, 0), (number, 0));
        Box::new(Self { typewriter, sense: Sense::new(1), identifier })
    }

    /// Reads the input of the operator, and waits if there is none.
    ///
    /// - `data`: the data of the command.
    fn read(&self, data: &mut Transfer<'_>) -> Result<UnitStatus, LineLost> {
        self.typewriter.ask()?;
        loop {
            match self.typewriter.wait_for_input(INPUT_INTERVAL)? {
                Some(Input::Data(line)) => {
                    data.put(&line);
                    return Ok(UnitStatus::COMPLETE);
                }
                Some(Input::Break) => return Ok(UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION),
                None if data.is_stopped() => return Ok(UnitStatus::COMPLETE),
                None => {}
            }
        }
    }

    /// Reports an error if the operator cannot use the typewriter.
    fn examine(&mut self) -> Result<(), UnitStatus> {
        if self.typewriter.is_ready() {
            return Ok(());
        }
        self.sense.fail(Sense::INTERVENTION_REQUIRED);
        Err(UnitStatus::UNIT_CHECK)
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

    fn begin(&mut self) {
        self.typewriter.begin_use();
    }

    fn end(&mut self) {
        self.typewriter.end_use();
    }

    fn no_operation(&mut self) -> UnitStatus {
        self.examine().err().unwrap_or(UnitStatus::COMPLETE)
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if let Err(status) = self.examine() {
            return status;
        }
        let result = match command.code {
            command::WRITE | command::WRITE_LINE => {
                let mut text = data.take_all(LONGEST_TEXT);
                let ends_line = command.code == command::WRITE_LINE;
                self.typewriter.print(&mut text, ends_line).map(|()| UnitStatus::COMPLETE)
            }
            command::READ => self.read(data),
            command::ALARM => self.typewriter.ring().map(|()| UnitStatus::COMPLETE),
            _ => Ok(self.sense.fail(Sense::COMMAND_REJECT)),
        };
        result.unwrap_or_else(|LineLost| {
            self.sense.fail(match command.code {
                // The program must wait until the operator connects again.
                command::READ => Sense::INTERVENTION_REQUIRED,
                _ => Sense::EQUIPMENT_CHECK,
            })
        })
    }
}
