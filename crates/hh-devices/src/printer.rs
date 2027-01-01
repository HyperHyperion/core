// SPDX-License-Identifier: QPL-1.0
// PRINTER.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Enrico Sorichetti, 2012
//              (C) Copyright "Fish" (David B. Trout), 2017
// Translated to Rust from printer.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The line printer.

use hh_text::CodePage;

use crate::carriage::{Carriage, MOST_LINES};
use crate::output::{Output, OutputError};
use crate::text_length;

/// The largest number of columns in a line.
pub const COLUMNS: usize = 150;

/// The type of a line printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrinterModel {
    /// IBM 1403, with a paper tape for the carriage control.
    Ibm1403,
    /// IBM 3203 model 5.
    Ibm3203,
    /// IBM 3211.
    Ibm3211,
}

impl PrinterModel {
    /// Returns true if the printer has a paper tape and no forms control buffer.
    pub fn has_tape(self) -> bool {
        self == Self::Ibm1403
    }

    /// Returns the size of the forms control buffer, which is also the limit for the number of
    /// lines in a page.
    pub fn most_lines(self) -> usize {
        if self == Self::Ibm3211 { 180 } else { MOST_LINES }
    }

    /// Returns the size of the buffer with the characters on the print train.
    pub fn train_size(self) -> usize {
        match self {
            Self::Ibm1403 => 240,
            Self::Ibm3203 => 304,
            Self::Ibm3211 => 432,
        }
    }
}

/// A movement of the paper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    /// Moves the paper by a number of lines. If it is zero, the next line is on the same place.
    Space(usize),
    /// Moves the paper to the next line that has a channel.
    Skip(u8),
}

/// The channels that have a special function, and that the paper passed in a movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Passed {
    /// The paper passed channel 9.
    pub channel_9: bool,
    /// The paper passed channel 12, which is usually near the end of a page.
    pub channel_12: bool,
}

/// The reason why a printer could not do an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrinterError {
    /// The output had an error.
    Output(OutputError),
    /// No line has the channel.
    NoChannel,
}

impl From<OutputError> for PrinterError {
    fn from(error: OutputError) -> Self {
        Self::Output(error)
    }
}

/// A line printer.
pub struct Printer {
    output: Output,
    page: &'static CodePage,
    model: PrinterModel,
    carriage: Carriage,
    /// The line at which the paper is, from 1.
    line: usize,
    /// The data of the last line, in the character set of the guest.
    line_buffer: [u8; COLUMNS],
    /// The last operation printed a line and did not move the paper.
    is_on_printed_line: bool,
    /// The next skip always goes to a new page.
    needs_new_page: bool,
    /// Put a carriage return at the end of each line.
    has_carriage_return: bool,
    /// Print uppercase letters in place of lowercase letters.
    pub folds: bool,
    /// The device stopped. The operator must start it again.
    pub is_stopped: bool,
}

impl Printer {
    /// Makes a printer with paper at line 1.
    ///
    /// - `model`: the type.
    /// - `output`: the place for the text.
    /// - `carriage`: the length of a page and its stops.
    /// - `has_carriage_return`: put a carriage return at the end of each line.
    /// - `page`: the character sets.
    pub fn new(
        model: PrinterModel,
        output: Output,
        carriage: Carriage,
        has_carriage_return: bool,
        page: &'static CodePage,
    ) -> Self {
        Self {
            output,
            page,
            model,
            carriage,
            line: 1,
            line_buffer: [0; COLUMNS],
            is_on_printed_line: false,
            needs_new_page: false,
            has_carriage_return,
            folds: false,
            is_stopped: false,
        }
    }

    /// Returns the type.
    pub fn model(&self) -> PrinterModel {
        self.model
    }

    /// Returns true if the printer can print.
    pub fn is_ready(&self) -> bool {
        !self.is_stopped && self.output.is_ready()
    }

    /// Returns the line at which the paper is, from 1.
    pub fn line(&self) -> usize {
        self.line
    }

    /// Returns the carriage control.
    pub fn carriage(&self) -> &Carriage {
        &self.carriage
    }

    /// Replaces the carriage control. The printer then assumes that the paper is at line 1.
    ///
    /// - `carriage`: the new carriage control.
    pub fn set_carriage(&mut self, carriage: Carriage) {
        self.carriage = carriage;
        self.line = 1;
    }

    /// Records that the operator replaced the characters. The next skip goes to a new page.
    pub fn change_characters(&mut self) {
        self.needs_new_page = true;
    }

    /// Returns the data of the last line, in the character set of the guest.
    pub fn line_buffer(&self) -> &[u8; COLUMNS] {
        &self.line_buffer
    }

    /// Replaces the data of the last line, but does not print them.
    ///
    /// - `data`: the data.
    pub fn set_line_buffer(&mut self, data: &[u8]) {
        self.line_buffer = [0; COLUMNS];
        let count = data.len().min(COLUMNS);
        self.line_buffer[..count].copy_from_slice(&data[..count]);
    }

    /// Prints a line, and then moves the paper.
    ///
    /// - `data`: the characters, in the character set of the guest.
    /// - `movement`: the movement.
    pub fn print(&mut self, data: &[u8], movement: Movement) -> Result<Passed, PrinterError> {
        let mut text = self.compose(data);
        self.is_on_printed_line = movement == Movement::Space(0);
        self.do_movement(movement, false, &mut text)
    }

    /// Moves the paper.
    ///
    /// - `movement`: the movement.
    pub fn move_paper(&mut self, movement: Movement) -> Result<Passed, PrinterError> {
        self.do_movement(movement, true, &mut Vec::new())
    }

    /// Makes the text of a line for the host.
    ///
    /// - `data`: see [`Printer::print`].
    fn compose(&mut self, data: &[u8]) -> Vec<u8> {
        // The 3203 ignores the index.
        let index = if self.model == PrinterModel::Ibm3203 { 0 } else { self.carriage.index };
        let start = usize::try_from(index - 1).unwrap_or(0);
        let data = data.get(usize::from(index.min(0).unsigned_abs())..).unwrap_or(&[]);
        let count = data.len().min(COLUMNS - start);
        self.line_buffer = [0; COLUMNS];
        self.line_buffer[start..start + count].copy_from_slice(&data[..count]);

        let mut text = Vec::with_capacity(COLUMNS + 4);
        text.resize(start, b' ');
        text.extend(data[..count].iter().map(|&character| {
            match self.page.to_host[usize::from(character)] {
                0 => b' ',
                character if self.folds => character.to_ascii_uppercase(),
                character => character,
            }
        }));
        text.truncate(text_length(&text));
        if self.has_carriage_return {
            text.push(b'\r');
        }
        text
    }

    /// Moves the paper, and writes the text and the control characters.
    ///
    /// - `movement`: the movement.
    /// - `is_immediate`: the printer does not print a line before the movement.
    /// - `text`: the text of the line.
    fn do_movement(
        &mut self,
        movement: Movement,
        is_immediate: bool,
        text: &mut Vec<u8>,
    ) -> Result<Passed, PrinterError> {
        let result = match movement {
            Movement::Space(lines) => Ok(self.space(lines, text)),
            Movement::Skip(channel) => {
                self.skip(channel, is_immediate, text).map(|()| Passed::default())
            }
        };
        self.output.write(text)?;
        result
    }

    /// Moves the paper by a number of lines.
    ///
    /// - `lines`: the number of lines.
    /// - `text`: gets the control characters.
    fn space(&mut self, lines: usize, text: &mut Vec<u8>) -> Passed {
        if lines == 0 {
            text.push(b'\r');
        }
        text.resize(text.len() + lines, b'\n');
        let passed = Passed {
            channel_9: self.carriage.passes(self.line, lines, 9),
            channel_12: self.carriage.passes(self.line, lines, 12),
        };
        self.line = (self.line + lines - 1) % self.carriage.lines + 1;
        passed
    }

    /// Moves the paper to a channel.
    ///
    /// - `channel`: the channel.
    /// - `is_immediate`: see [`Printer::do_movement`].
    /// - `text`: gets the control characters.
    fn skip(
        &mut self,
        channel: u8,
        is_immediate: bool,
        text: &mut Vec<u8>,
    ) -> Result<(), PrinterError> {
        let was_on_printed_line = std::mem::take(&mut self.is_on_printed_line);
        let must_move = !is_immediate || was_on_printed_line;
        if !must_move && self.carriage.is_stop(self.line, channel) {
            return Ok(());
        }
        let Some(stop) = self.carriage.next_stop(self.line, channel) else {
            self.needs_new_page = false;
            if self.model.has_tape() {
                // The paper does not stop until the operator stops the printer.
                self.is_stopped = true;
            } else {
                // The printer stops after it finds line 1 for the second time.
                let lines = 2 * self.carriage.lines - self.line + 1;
                text.resize(text.len() + lines, b'\n');
                self.line = 1;
            }
            return Err(PrinterError::NoChannel);
        };
        if stop <= self.line || std::mem::take(&mut self.needs_new_page) {
            self.needs_new_page = false;
            text.push(b'\x0C');
            self.line = 1;
        }
        text.resize(text.len() + stop - self.line, b'\n');
        self.line = stop;
        Ok(())
    }
}
