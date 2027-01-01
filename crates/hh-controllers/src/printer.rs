// SPDX-License-Identifier: QPL-1.0
// PRINTER.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Enrico Sorichetti, 2012
//              (C) Copyright "Fish" (David B. Trout), 2017
// Translated to Rust from printer.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the line printers 1403, 3203 and 3211.

use std::path::Path;
use std::sync::{Arc, Mutex};

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::carriage::Carriage;
use hh_devices::output::{Output, OutputError};
use hh_devices::printer::{COLUMNS, Movement, Passed, Printer, PrinterError, PrinterModel};

use crate::arguments::{Argument, host_error};
use crate::device::{description, identifier, lock, ready_signal, start, type_number};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel, PanelError};

/// The command codes that do not print and do not move the paper.
mod command {
    /// Reads the data of the last line.
    pub const READ_LINE_BUFFER: u8 = 0x02;
    /// Writes the data of the last line, but does not print them.
    pub const WRITE_LINE_BUFFER: u8 = 0x05;
    /// Reads the check data of the last line, or the position of the paper.
    pub const READ_CHECK_DATA: u8 = 0x06;
    /// Permits the diagnostic read commands that follow it.
    pub const DIAGNOSTIC_GATE: u8 = 0x07;
    /// Reads the characters on the print train.
    pub const READ_TRAIN: u8 = 0x0A;
    /// Reads the forms control buffer.
    pub const READ_FORMS: u8 = 0x12;
    /// Prints lowercase letters.
    pub const UNFOLD: u8 = 0x23;
    /// Prints uppercase letters in place of lowercase letters.
    pub const FOLD: u8 = 0x43;
    /// Loads the forms control buffer.
    pub const LOAD_FORMS: u8 = 0x63;
    /// Opens the cover.
    pub const RAISE_COVER: u8 = 0x6B;
    /// A character that the printer does not have is not an error.
    pub const BLOCK_DATA_CHECK: u8 = 0x73;
    /// A character that the printer does not have is an error.
    pub const ALLOW_DATA_CHECK: u8 = 0x7B;
    /// Does not move the paper.
    pub const SKIP_TO_CHANNEL_0: u8 = 0x83;
    /// Permits a load of the characters for the 1403.
    pub const TRAIN_GATE: u8 = 0xEB;
    /// Loads the characters on the print train, and selects uppercase letters.
    pub const LOAD_TRAIN_AND_FOLD: u8 = 0xF3;
    /// Loads the characters on the print train.
    pub const LOAD_TRAIN: u8 = 0xFB;
}

/// The sense bits that only printers have.
mod sense {
    /// The first byte: the data for a buffer of the printer are not correct.
    pub const LOAD_CHECK: u8 = 0x02;
    /// The first byte: the paper passed channel 9.
    pub const CHANNEL_9: u8 = 0x01;
    /// The second byte: the printer did not find the position of the paper.
    pub const POSITION_CHECK: u8 = 0x10;
}

/// The number of columns in the line buffer that the diagnostic commands use.
const LINE_BUFFER: usize = 132;
/// The check data for a column without an error.
const NO_CHECK: u8 = 0x04;

/// The types of line printers.
pub(crate) struct PrinterType;

impl DeviceType for PrinterType {
    fn names(&self) -> &'static [&'static str] {
        &["1403", "3203", "3211"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let model = match name {
            "1403" => PrinterModel::Ibm1403,
            "3203" => PrinterModel::Ibm3203,
            _ => PrinterModel::Ibm3211,
        };
        let medium = arguments.first().ok_or(ConfigurationError::Missing("the file"))?;
        let Options { carriage, appends, has_carriage_return, is_socket } =
            Options::read(model, arguments)?;
        let output = if let Some(program) = medium.strip_prefix('|') {
            Output::program(program)
        } else if is_socket {
            Output::socket(medium, ready_signal(line))
        } else {
            Output::file(Path::new(medium), appends)
        };
        let output = output.map_err(host_error(medium))?;
        let printer = Printer::new(model, output, carriage, has_carriage_return, environment.page);
        let shown = [("sockdev", is_socket), ("crlf", has_carriage_return), ("append", appends)];
        let printer = Arc::new(Mutex::new(printer));
        let unit = PrinterUnit {
            printer: Arc::clone(&printer),
            model,
            sense: Sense::new(2),
            identifier: identifier((0x2821, 1), (type_number(name), 1)),
            is_identified: environment.identifies_old_devices,
            train: vec![0; model.train_size()],
            is_gate_open: false,
        };
        let description = description(medium, &shown);
        let panel = PrinterPanel { printer, line: line.clone(), description };
        Ok(Device { unit: Box::new(unit), panel: Box::new(panel) })
    }
}

/// The options of a printer in the configuration.
struct Options {
    carriage: Carriage,
    appends: bool,
    has_carriage_return: bool,
    is_socket: bool,
}

impl Options {
    /// Reads the options.
    ///
    /// - `model`: the type of the printer.
    /// - `arguments`: the arguments. The first one is not an option.
    fn read(model: PrinterModel, arguments: &[String]) -> Result<Self, ConfigurationError> {
        let mut carriage = Carriage::default();
        let (mut lines, mut lines_per_inch, mut index) = (None, None, 0);
        let (mut appends, mut has_carriage_return, mut is_socket) = (false, false, false);
        for argument in Argument::all(arguments, 1) {
            if let Some(tape) = argument.value("cctape").filter(|_| model.has_tape()) {
                carriage = Carriage::named(tape)
                    .map_or_else(|| Carriage::from_tape(tape), Ok)
                    .map_err(|reason| argument.error(reason))?;
            } else if let Some(buffer) = argument.value("fcb").filter(|_| !model.has_tape()) {
                let current = lines.take().unwrap_or(carriage.lines);
                carriage = Carriage::named(buffer)
                    .map_or_else(|| Carriage::from_buffer(buffer, current), Ok)
                    .map_err(|reason| argument.error(reason))?;
            } else if let Some(value) = argument.value("index").filter(|_| !model.has_tape()) {
                index = argument.number(value, |index| (-31..=31).contains(&index))?;
            } else if let Some(value) = argument.value("lpi") {
                let is_correct = |lines| matches!(lines, 6 | 8);
                lines_per_inch = Some(argument.number(value, is_correct)?);
            } else if let Some(value) = argument.value("lpp") {
                let is_correct = |lines| (1..model.most_lines()).contains(&lines);
                lines = Some(argument.number(value, is_correct)?);
            } else {
                match argument.text.to_ascii_lowercase().as_str() {
                    "append" | "noclear" => appends = true,
                    "crlf" => has_carriage_return = true,
                    "sockdev" => is_socket = true,
                    // These options have no effect in Hyperion.
                    "fcbcheck" | "nofcbcheck" if !model.has_tape() => {}
                    _ => return Err(argument.unknown()),
                }
            }
        }
        carriage.lines = lines.unwrap_or(carriage.lines);
        carriage.lines_per_inch = lines_per_inch.unwrap_or(carriage.lines_per_inch);
        carriage.index = index;
        carriage.check(model.has_tape()).map_err(|reason| ConfigurationError::Argument {
            position: 1,
            text: arguments[0].clone(),
            reason,
        })?;
        if is_socket && has_carriage_return {
            return Err(ConfigurationError::Conflict("sockdev", "crlf"));
        }
        if is_socket && appends {
            return Err(ConfigurationError::Conflict("sockdev", "append"));
        }
        Ok(Self { carriage, appends, has_carriage_return, is_socket })
    }
}

/// The side for the operator.
struct PrinterPanel {
    printer: Arc<Mutex<Printer>>,
    line: DeviceLine,
    description: String,
}

impl Panel for PrinterPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::Printer
    }

    fn describe(&self) -> String {
        description(&self.description, &[("(stopped)", lock(&self.printer).is_stopped)])
    }

    fn start(&self) -> Result<(), PanelError> {
        start(&mut lock(&self.printer).is_stopped, &self.line)
    }

    fn stop(&self) -> Result<(), PanelError> {
        lock(&self.printer).is_stopped = true;
        Ok(())
    }
}

/// The control unit of a line printer.
struct PrinterUnit {
    printer: Arc<Mutex<Printer>>,
    model: PrinterModel,
    sense: Sense,
    identifier: [u8; 7],
    /// The command `SENSE ID` is available.
    is_identified: bool,
    /// The characters on the print train.
    train: Vec<u8>,
    /// The channel program did one of the gate commands.
    is_gate_open: bool,
}

/// Returns the movement in a command that prints a line or moves the paper.
///
/// - `code`: the command code.
fn movement(code: u8) -> Option<Movement> {
    let number = code >> 3;
    match number {
        0..=3 => Some(Movement::Space(number.into())),
        0x11..=0x1C => Some(Movement::Skip(number - 0x10)),
        _ => None,
    }
}

impl PrinterUnit {
    /// Examines if the printer can operate.
    fn prepare(&mut self) -> Result<(), UnitStatus> {
        if lock(&self.printer).is_ready() {
            return Ok(());
        }
        self.sense.fail(Sense::INTERVENTION_REQUIRED);
        // The printer does not accept the command. Thus the status has no end of the command.
        Err(UnitStatus::UNIT_CHECK)
    }

    /// Returns the status after the printer printed a line or moved the paper.
    ///
    /// - `result`: the result of the operation.
    fn finish(&mut self, result: Result<Passed, PrinterError>) -> UnitStatus {
        let Passed { channel_9, channel_12 } = match result {
            Ok(passed) => passed,
            Err(error) => return self.fail(error),
        };
        let status =
            if channel_9 { self.sense.fail(sense::CHANNEL_9) } else { UnitStatus::COMPLETE };
        if channel_12 { status | UnitStatus::UNIT_EXCEPTION } else { status }
    }

    /// Returns the status for an error.
    ///
    /// - `error`: the error.
    fn fail(&mut self, error: PrinterError) -> UnitStatus {
        match error {
            PrinterError::Output(OutputError::Failed) => self.sense.fail(Sense::EQUIPMENT_CHECK),
            PrinterError::NoChannel if !self.model.has_tape() => {
                let status = self.sense.fail(Sense::EQUIPMENT_CHECK | Sense::DATA_CHECK);
                self.sense.bytes_mut()[1] = sense::POSITION_CHECK;
                status
            }
            PrinterError::NoChannel | PrinterError::Output(OutputError::NotReady) => {
                self.sense.fail(Sense::INTERVENTION_REQUIRED)
            }
        }
    }

    /// Loads the forms control buffer.
    ///
    /// - `data`: the data of the command.
    fn load_forms(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        let next = || {
            let mut byte = [0];
            (data.take(&mut byte) == 1).then_some(byte[0])
        };
        let Some(carriage) = Carriage::load(self.model.most_lines(), next) else {
            return self.sense.fail(sense::LOAD_CHECK);
        };
        lock(&self.printer).set_carriage(carriage);
        if self.model == PrinterModel::Ibm3211 {
            // The 3211 does not report an incorrect length for this command.
            data.ignore_rest();
        }
        UnitStatus::COMPLETE
    }

    /// Loads the characters on the print train.
    ///
    /// - `folds`: print uppercase letters in place of lowercase letters.
    /// - `data`: the data of the command.
    fn load_train(&mut self, folds: bool, data: &mut Transfer<'_>) -> UnitStatus {
        let mut train = vec![0; self.train.len()];
        if data.take(&mut train) < train.len() {
            return self.sense.fail(sense::LOAD_CHECK);
        }
        self.train = train;
        let mut printer = lock(&self.printer);
        printer.folds = folds;
        printer.change_characters();
        UnitStatus::COMPLETE
    }

    /// Reads the forms control buffer. The bytes after the last line are zero.
    ///
    /// - `data`: the data of the command.
    fn read_forms(&self, data: &mut Transfer<'_>) {
        let mut bytes = lock(&self.printer).carriage().to_buffer();
        bytes.resize(self.model.most_lines(), 0);
        data.put(&bytes);
    }

    /// Reads the check data, or the position of the paper after a gate command.
    ///
    /// - `data`: the data of the command.
    fn read_check_data(&self, data: &mut Transfer<'_>) {
        if self.is_gate_open {
            let line = lock(&self.printer).line() as u8;
            // The printer counts from zero, adds 2 and sends the bits from right to left.
            data.put(&[line.wrapping_add(1).reverse_bits()]);
        } else {
            data.put(&[NO_CHECK; LINE_BUFFER]);
        }
    }

    /// Does a command that does not print and does not move the paper. The result is `None` if
    /// the printer does not have the command.
    ///
    /// - `code`: the command code.
    /// - `data`: the data of the command.
    fn control(&mut self, code: u8, data: &mut Transfer<'_>) -> Option<UnitStatus> {
        let (is_1403, is_gate_open) = (self.model.has_tape(), self.is_gate_open);
        match code {
            command::BLOCK_DATA_CHECK | command::ALLOW_DATA_CHECK => {}
            command::READ_LINE_BUFFER => {
                data.put(&lock(&self.printer).line_buffer()[..LINE_BUFFER]);
            }
            command::READ_CHECK_DATA => self.read_check_data(data),
            command::DIAGNOSTIC_GATE if !is_1403 => self.is_gate_open = true,
            command::READ_TRAIN if !is_1403 && is_gate_open => {
                data.put(&self.train);
            }
            command::READ_FORMS if !is_1403 && is_gate_open => self.read_forms(data),
            command::UNFOLD | command::FOLD if !is_1403 => {
                lock(&self.printer).folds = code == command::FOLD;
            }
            command::LOAD_FORMS if !is_1403 => return Some(self.load_forms(data)),
            command::RAISE_COVER if !is_1403 => {}
            command::SKIP_TO_CHANNEL_0 if self.model == PrinterModel::Ibm3211 => {}
            command::TRAIN_GATE if is_1403 => self.is_gate_open = true,
            command::LOAD_TRAIN_AND_FOLD if is_1403 && is_gate_open => {
                return Some(self.load_train(true, data));
            }
            command::LOAD_TRAIN if !is_1403 || is_gate_open => {
                return Some(self.load_train(false, data));
            }
            _ if self.is_diagnostic_write(code) => {
                let mut line = [0; LINE_BUFFER];
                let count = data.take(&mut line);
                lock(&self.printer).set_line_buffer(&line[..count]);
            }
            _ => return None,
        }
        Some(UnitStatus::COMPLETE)
    }

    /// Returns true if a command writes the line buffer and does not print. The 1403 has one
    /// such command for each movement of the paper.
    ///
    /// - `code`: the command code.
    fn is_diagnostic_write(&self, code: u8) -> bool {
        match self.model {
            PrinterModel::Ibm1403 => code & 7 == 5 && movement(code).is_some(),
            PrinterModel::Ibm3203 => false,
            PrinterModel::Ibm3211 => code == command::WRITE_LINE_BUFFER,
        }
    }
}

impl ControlUnit for PrinterUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        use command::{DIAGNOSTIC_GATE, LOAD_FORMS, LOAD_TRAIN, LOAD_TRAIN_AND_FOLD};
        // The 3203 examines the length of all commands.
        self.model != PrinterModel::Ibm3203
            && (code & 7 == code::NO_OPERATION || code == DIAGNOSTIC_GATE)
            && !matches!(code, LOAD_FORMS | LOAD_TRAIN | LOAD_TRAIN_AND_FOLD)
    }

    fn identifier(&self) -> &[u8] {
        if self.is_identified { &self.identifier } else { &[] }
    }

    fn no_operation(&mut self) -> UnitStatus {
        self.prepare().map_or_else(|status| status, |()| UnitStatus::COMPLETE)
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.previous.is_none() {
            self.is_gate_open = false;
        }
        if let Err(status) = self.prepare() {
            return status;
        }
        let code = command.code;
        let result = match (code & 7, movement(code)) {
            (1, Some(movement)) => {
                let mut line = [0; COLUMNS];
                let count = data.take(&mut line);
                lock(&self.printer).print(&line[..count], movement)
            }
            (3, Some(movement)) => lock(&self.printer).move_paper(movement),
            _ => {
                return self.control(code, data).unwrap_or_else(|| {
                    self.sense.fail(Sense::COMMAND_REJECT);
                    UnitStatus::UNIT_CHECK
                });
            }
        };
        self.finish(result)
    }
}
