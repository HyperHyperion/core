// SPDX-License-Identifier: QPL-1.0
// COMMADPT.C   (C) Copyright Roger Bowler & Others, 2002-2012
//              (C) Copyright, MHP, 2007-2008 (see below)
//              TTY Mode Additions (C) Copyright, 2007 MHP <ikj1234i at yahoo dot com>
//              2741 Mode Additions (C) Copyright, 2008 MHP <ikj1234i at yahoo dot com>
// Translated to Rust from commadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The protocol Binary Synchronous Communications (BSC), which moves blocks of data.
//!
//! The line has no Telnet protocol. Thus a different emulator, or a program that uses the same
//! protocol, can be at the other end.

use super::{Discipline, Ending, Poll, Reply};

const START_OF_HEADING: u8 = 0x01;
const START_OF_TEXT: u8 = 0x02;
const END_OF_TEXT: u8 = 0x03;
/// The first character of a control sequence.
const ESCAPE: u8 = 0x10;
/// The end of a part of a block. The same transmission continues after it.
const END_OF_PART: u8 = 0x1F;
const END_OF_BLOCK: u8 = 0x26;
/// Asks for an answer.
const ENQUIRY: u8 = 0x2D;
/// The line sends this character when it has no data. It is not a part of the data.
const IDLE: u8 = 0x32;
const END_OF_TRANSMISSION: u8 = 0x37;
const NEGATIVE_ANSWER: u8 = 0x3D;

/// The number of bytes after which the other end must wait for the program.
const LARGEST_INPUT: usize = 0x1_0000;
/// The largest number of characters in an entry of a polling list.
const LONGEST_POLL: usize = 7;

/// The meaning of the characters that arrive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    /// The characters control the line.
    #[default]
    Control,
    /// The characters are text or control characters.
    Text,
    /// All characters are data, unless there is an `ESCAPE` before them.
    Transparent,
}

/// The state of a BSC line.
#[derive(Default)]
pub(super) struct Bisync {
    /// The bytes that arrived.
    input: Vec<u8>,
    mode: Mode,
    /// The last byte was an `ESCAPE`.
    is_escaped: bool,
    /// The data for the program, as far as they arrived.
    block: Vec<u8>,
    /// The data that the last command had no storage for.
    rest: Vec<u8>,
    /// The program gets a byte with error information after each end of a block.
    has_error_index: bool,
    /// The program wrote while there was input. It must read before it can write.
    has_lost_data: bool,
    /// The program wrote transparent text, and did not end it.
    is_transparent: bool,
    /// The index byte of the station that the program polls.
    station: Option<u8>,
}

impl Bisync {
    /// Adds the end of a block to the data of the program.
    ///
    /// - `byte`: the control character.
    fn end_block(&mut self, byte: u8) {
        self.block.push(byte);
        if self.has_error_index {
            self.block.push(0);
        }
    }

    /// Moves a byte from the line to the data of the program. The result is not `None` if the
    /// command ends.
    ///
    /// - `byte`: the byte.
    fn add(&mut self, byte: u8) -> Option<Ending> {
        if !std::mem::take(&mut self.is_escaped) {
            if byte == ESCAPE {
                self.is_escaped = true;
                return None;
            }
            return match self.mode {
                Mode::Transparent => {
                    self.block.push(byte);
                    None
                }
                _ => self.add_character(byte),
            };
        }
        match (self.mode, byte) {
            (_, IDLE) => return None,
            (Mode::Transparent, ESCAPE) => {
                self.block.push(byte);
                return None;
            }
            // The protocol does not have these sequences.
            (Mode::Control, 0..=0x01 | 0x03..=0x5F | 0x80..) => return None,
            _ => self.block.push(ESCAPE),
        }
        match (self.mode, byte) {
            (Mode::Transparent, END_OF_PART) => {
                self.mode = Mode::Text;
                self.end_block(byte);
                None
            }
            (Mode::Transparent, END_OF_BLOCK | END_OF_TEXT) => {
                self.end_block(byte);
                Some(Ending::Complete)
            }
            (_, ENQUIRY) | (Mode::Control | Mode::Text, 0x60..=0x7F) => {
                // The second group has the positive answers.
                self.block.push(byte);
                Some(Ending::Complete)
            }
            (_, START_OF_TEXT) => {
                self.mode = Mode::Transparent;
                self.block.push(byte);
                None
            }
            _ => {
                self.block.push(byte);
                None
            }
        }
    }

    /// Moves a character that has no `ESCAPE` before it, and that is not in transparent text.
    ///
    /// - `byte`: the character.
    fn add_character(&mut self, byte: u8) -> Option<Ending> {
        let is_text = self.mode == Mode::Text;
        match byte {
            IDLE => return None,
            END_OF_BLOCK | END_OF_TEXT if is_text => {
                self.end_block(byte);
                return Some(Ending::Complete);
            }
            END_OF_PART if is_text => {
                self.end_block(byte);
                return None;
            }
            _ => self.block.push(byte),
        }
        match byte {
            START_OF_HEADING | START_OF_TEXT => self.mode = Mode::Text,
            ENQUIRY | NEGATIVE_ANSWER => return Some(Ending::Complete),
            END_OF_TRANSMISSION if !is_text => return Some(Ending::Exception),
            _ => {}
        }
        None
    }
}

impl Discipline for Bisync {
    fn connect(&mut self) -> Vec<u8> {
        *self = Self { has_error_index: self.has_error_index, ..Self::default() };
        Vec::new()
    }

    fn clear(&mut self) {
        self.connect();
    }

    fn receive(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.input.extend(bytes);
        Vec::new()
    }

    fn is_full(&self) -> bool {
        self.input.len() >= LARGEST_INPUT
    }

    fn must_write(&self) -> bool {
        self.is_transparent
    }

    fn set_mode(&mut self, mode: u8) {
        self.has_error_index = mode & 0x40 != 0;
    }

    fn prepare(&mut self) -> Option<Ending> {
        (!self.input.is_empty()).then_some(Ending::Complete)
    }

    fn read(&mut self) -> Option<Reply> {
        if !self.rest.is_empty() {
            return Some(Reply { data: std::mem::take(&mut self.rest), ending: Ending::Complete });
        }
        if std::mem::take(&mut self.has_lost_data) {
            self.input.clear();
            return Some(Reply { data: Vec::new(), ending: Ending::Complete });
        }
        let input = std::mem::take(&mut self.input);
        let mut ending = None;
        let mut used = 0;
        while ending.is_none() && used < input.len() {
            ending = self.add(input[used]);
            used += 1;
        }
        self.input = input[used..].to_vec();
        let ending = ending?;
        self.mode = Mode::Control;
        Some(Reply { data: std::mem::take(&mut self.block), ending })
    }

    fn keep(&mut self, rest: &[u8]) {
        self.rest = rest.to_vec();
    }

    fn write(&mut self, data: &[u8]) -> Result<Vec<u8>, Ending> {
        if !self.input.is_empty() {
            self.has_lost_data = true;
            return Err(Ending::Exception);
        }
        self.is_transparent = false;
        let mut is_escaped = false;
        let mut output = Vec::with_capacity(data.len() + 8);
        for &byte in data {
            output.push(byte);
            if self.is_transparent {
                // The other end must see that this byte is not a control character.
                if byte == ESCAPE {
                    output.push(ESCAPE);
                }
                continue;
            }
            let follows_escape = std::mem::replace(&mut is_escaped, byte == ESCAPE);
            match byte {
                START_OF_TEXT if follows_escape => self.is_transparent = true,
                END_OF_TEXT | END_OF_BLOCK if !follows_escape => break,
                _ => {}
            }
        }
        Ok(output)
    }

    fn poll(&mut self, next: &mut dyn FnMut() -> Option<u8>) -> Poll {
        let mut output = vec![IDLE, IDLE];
        let Some(first) = next() else { return Poll::End(Ending::Complete) };
        let mut byte = first;
        for _ in 0..LONGEST_POLL {
            output.push(byte);
            let following = next();
            match (byte, following) {
                (ENQUIRY, Some(index)) => {
                    self.station = Some(index);
                    return Poll::Ask(output);
                }
                (ENQUIRY, None) | (_, None) => break,
                (_, Some(following)) => byte = following,
            }
        }
        Poll::End(Ending::BadList)
    }

    fn answer(&mut self) -> Option<Ending> {
        let start = self.input.iter().position(|&byte| byte != IDLE)?;
        if self.input[start] == END_OF_TRANSMISSION {
            self.input.drain(..=start);
            return Some(Ending::Complete);
        }
        self.input.drain(..start);
        // The program reads the index byte before the data of the station.
        self.block.extend(self.station.take());
        Some(Ending::Skip)
    }
}
