// SPDX-License-Identifier: QPL-1.0
// PRINTER.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Enrico Sorichetti, 2012
//              (C) Copyright "Fish" (David B. Trout), 2017
// Translated to Rust from printer.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The carriage of a line printer: the length of a page, and the lines at which a skip stops.
//!
//! The 1403 reads the stops from a paper tape with holes. The 3203 and 3211 have a forms
//! control buffer, which the program can load. This module has one type for both.

use std::ops::RangeInclusive;

/// The number of channels. A channel is a name for the lines at which a skip stops.
pub const CHANNELS: u8 = 12;
/// The largest number of lines in a page of a 1403 or 3203.
pub const MOST_LINES: usize = 256;
/// The largest number of stops in a forms control buffer, without the last line.
const MOST_STOPS: usize = 30;
/// The number of lines in the usual page.
const USUAL_LINES: usize = 66;

/// The flags in the bytes of a forms control buffer.
mod flag {
    /// In the first byte: the byte has the index.
    pub const INDEX: u8 = 0x80;
    /// In the index: the printer moves the line to the left.
    pub const LEFT: u8 = 0x40;
    /// In the first line: 8 lines for each inch. In a different line: the last line.
    pub const LAST: u8 = 0x10;
    /// This flag is an error in the first byte.
    pub const INVALID: u8 = 0x20;
}

/// The standard forms: the name, the number of lines, and the line of each channel.
const FORMS: [(&str, usize, [usize; CHANNELS as usize]); 4] = [
    ("legacy", 66, [1, 7, 13, 19, 25, 31, 37, 43, 63, 49, 55, 61]),
    ("fcb2std2", 66, [1, 7, 13, 19, 25, 31, 37, 43, 49, 55, 61, 63]),
    ("fcb2id1", 88, [1, 8, 15, 22, 29, 36, 43, 50, 57, 64, 71, 78]),
    ("hardware", 66, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
];

/// The carriage control of a printer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carriage {
    /// One set of channels for each line. Line 1 is the first element.
    stops: [u16; MOST_LINES],
    /// The number of lines in a page.
    pub lines: usize,
    /// The number of lines in an inch, 6 or 8.
    pub lines_per_inch: u8,
    /// The number of columns by which the printer moves each line: to the right if it is
    /// positive, and to the left if it is negative. Column 1 has the number 1. Zero and 1 are
    /// the same.
    pub index: i8,
}

impl Default for Carriage {
    fn default() -> Self {
        Self::from_lines(FORMS[0].1, &FORMS[0].2)
    }
}

impl Carriage {
    /// Makes a carriage without stops.
    ///
    /// - `lines`: the number of lines in a page.
    fn empty(lines: usize) -> Self {
        Self { stops: [0; MOST_LINES], lines, lines_per_inch: 6, index: 0 }
    }

    /// Makes a carriage in which each channel has a maximum of one line.
    ///
    /// - `lines`: the number of lines in a page.
    /// - `channels`: the line of each channel, or zero.
    fn from_lines(lines: usize, channels: &[usize]) -> Self {
        let mut carriage = Self::empty(lines);
        for (channel, &line) in (1..).zip(channels) {
            carriage.add_stop(line, channel);
        }
        carriage
    }

    /// Returns a standard form.
    ///
    /// - `name`: the name.
    pub fn named(name: &str) -> Option<Self> {
        // Hyperion uses a shorter name for the forms control buffer with this form.
        let name = if name.eq_ignore_ascii_case("fcb2std") { "fcb2std2" } else { name };
        let (_, lines, channels) =
            FORMS.iter().find(|(known, ..)| known.eq_ignore_ascii_case(name))?;
        Some(Self::from_lines(*lines, channels))
    }

    /// Makes the carriage from the text that describes a paper tape, such as
    /// `(1=1,7=2,63=(9,12))`. Each part has the line and its channels.
    ///
    /// - `text`: the text.
    pub fn from_tape(text: &str) -> Result<Self, String> {
        let inner = text
            .strip_prefix('(')
            .and_then(|text| text.strip_suffix(')'))
            .ok_or_else(|| format!("{text:?} is not the name of a form"))?;
        let mut carriage = Self::empty(USUAL_LINES);
        let mut rest = inner;
        while !rest.is_empty() {
            let (line, after) =
                rest.split_once('=').ok_or_else(|| format!("{rest:?} has no \"=\""))?;
            let line = number(line, 1..=MOST_LINES)?;
            // The channels of one line are a list in parentheses, or one number.
            let (channels, after) = match after.strip_prefix('(') {
                Some(list) => list.split_once(')').ok_or("a list has no \")\"")?,
                None => after.split_at(after.find(',').unwrap_or(after.len())),
            };
            for channel in channels.split(',') {
                carriage.add_stop(line, number(channel, 1..=CHANNELS.into())? as u8);
            }
            rest = match after.strip_prefix(',') {
                Some(next) => next,
                None if after.is_empty() => after,
                None => return Err(format!("there must be a comma before {after:?}")),
            };
        }
        Ok(carriage)
    }

    /// Makes the carriage from the text that describes a forms control buffer. The text has one
    /// of these formats:
    ///
    /// - `1:1,7:6`: the channel and its line, for each channel that has a line
    /// - 26 digits: the number of lines, then the line of each channel. Each number has two
    ///   digits.
    ///
    /// - `text`: the text.
    /// - `lines`: the number of lines in a page, for the first format.
    pub fn from_buffer(text: &str, lines: usize) -> Result<Self, String> {
        if text.contains(':') {
            let mut carriage = Self::empty(lines);
            for part in text.split(',') {
                let (channel, line) =
                    part.split_once(':').ok_or_else(|| format!("{part:?} has no \":\""))?;
                let (channel, line) =
                    (number(channel, 0..=CHANNELS.into())?, number(line, 0..=lines)?);
                if line != 0 && carriage.stops[line - 1] != 0 {
                    return Err(format!("line {line} has more than one channel"));
                }
                carriage.add_stop(line, channel as u8);
            }
            return Ok(carriage);
        }
        if text.len() != 2 * (1 + usize::from(CHANNELS))
            || !text.bytes().all(|digit| digit.is_ascii_digit())
        {
            return Err(format!("{text:?} is not the name of a form"));
        }
        let lines = number(&text[..2], 1..=99)?;
        let channels = (1..=usize::from(CHANNELS))
            .map(|channel| number(&text[2 * channel..][..2], 0..=lines))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::from_lines(lines, &channels))
    }

    /// Makes the carriage from a forms control buffer that the program loads. The result is
    /// `None` if the buffer is not correct.
    ///
    /// - `most_lines`: the size of the buffer in the printer.
    /// - `next`: returns the next byte of the program, or `None` after the last byte. This
    ///   function does not use more bytes than necessary.
    pub fn load(most_lines: usize, mut next: impl FnMut() -> Option<u8>) -> Option<Self> {
        let mut carriage = Self::empty(0);
        let mut byte = next()?;
        if byte & flag::INVALID != 0 {
            return None;
        }
        if byte & flag::INDEX != 0 {
            let columns = (byte & 0x1F) as i8;
            carriage.index = if byte & flag::LEFT != 0 { -columns } else { columns };
            byte = next()?;
        }
        let mut stops = 0;
        for line in 1..most_lines {
            let channel = byte & !flag::LAST;
            if channel > CHANNELS {
                return None;
            }
            carriage.add_stop(line, channel);
            if byte & flag::LAST != 0 {
                if line != 1 {
                    carriage.lines = line;
                    return Some(carriage);
                }
                carriage.lines_per_inch = 8;
            }
            stops += usize::from(channel != 0);
            if stops > MOST_STOPS {
                return None;
            }
            byte = next()?;
        }
        None
    }

    /// Returns the bytes of the forms control buffer, without the bytes after the last line.
    pub fn to_buffer(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.lines + 1);
        if self.index != 0 {
            let direction = if self.index < 0 { flag::LEFT } else { 0 };
            bytes.push(flag::INDEX | direction | self.index.unsigned_abs());
        }
        for (line, &stops) in (1..=self.lines).zip(&self.stops) {
            // The buffer has a maximum of one channel for each line.
            let channel = (1..=CHANNELS).find(|&channel| stops & bit(channel) != 0).unwrap_or(0);
            let is_flagged = line == self.lines || (line == 1 && self.lines_per_inch == 8);
            bytes.push(channel | if is_flagged { flag::LAST } else { 0 });
        }
        bytes
    }

    /// Examines if the stops are on the page, and if a buffer can contain them.
    ///
    /// - `is_tape`: the printer has a paper tape, which can have more stops.
    pub fn check(&self, is_tape: bool) -> Result<(), String> {
        let last = self.stops.iter().rposition(|&stops| stops != 0).map_or(0, |last| last + 1);
        if last > self.lines {
            return Err(format!("line {last} has a channel, but a page has {} lines", self.lines));
        }
        let count = self.stops[..self.lines - 1].iter().filter(|&&stops| stops != 0).count();
        if !is_tape && count > MOST_STOPS {
            return Err(format!("more than {MOST_STOPS} lines have a channel"));
        }
        Ok(())
    }

    /// Adds a stop.
    ///
    /// - `line`: the line, from 1. Nothing occurs if it is zero.
    /// - `channel`: the channel, from 1. Nothing occurs if it is zero.
    fn add_stop(&mut self, line: usize, channel: u8) {
        if line != 0 && channel != 0 {
            self.stops[line - 1] |= bit(channel);
        }
    }

    /// Returns true if a line has a channel.
    ///
    /// - `line`: the line, from 1.
    /// - `channel`: the channel.
    pub fn is_stop(&self, line: usize, channel: u8) -> bool {
        self.stops[line - 1] & bit(channel) != 0
    }

    /// Returns the next line that has a channel. If the page has no such line after the current
    /// line, the search continues on the next page.
    ///
    /// - `line`: the current line. The search examines it last.
    /// - `channel`: the channel.
    pub fn next_stop(&self, line: usize, channel: u8) -> Option<usize> {
        (line + 1..=self.lines).chain(1..=line).find(|&line| self.is_stop(line, channel))
    }

    /// Returns true if a movement of the paper passes a channel.
    ///
    /// - `line`: the line before the movement.
    /// - `count`: the number of lines. The last line is part of the movement.
    /// - `channel`: the channel.
    pub fn passes(&self, line: usize, count: usize, channel: u8) -> bool {
        (line + 1..=(line + count).min(self.lines)).any(|line| self.is_stop(line, channel))
    }
}

/// Returns the bit of a channel in a set of stops.
///
/// - `channel`: the channel, 1 to 12.
fn bit(channel: u8) -> u16 {
    0x8000 >> (channel - 1)
}

/// Reads a number from text.
///
/// - `text`: the digits.
/// - `range`: the correct values.
fn number(text: &str, range: RangeInclusive<usize>) -> Result<usize, String> {
    let value = text.parse().map_err(|_| format!("{text:?} is not a number"))?;
    if range.contains(&value) {
        Ok(value)
    } else {
        Err(format!("{value} is not in the range {} to {}", range.start(), range.end()))
    }
}
