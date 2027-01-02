// SPDX-License-Identifier: QPL-1.0
// COMMADPT.C   (C) Copyright Roger Bowler & Others, 2002-2012
//              (C) Copyright, MHP, 2007-2008 (see below)
//              TTY Mode Additions (C) Copyright, 2007 MHP <ikj1234i at yahoo dot com>
//              2741 Mode Additions (C) Copyright, 2008 MHP <ikj1234i at yahoo dot com>
// Translated to Rust from commadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The start-stop protocol of typewriter terminals. Each character has its own start and stop.
//!
//! A person uses a Telnet client as the terminal. The client usually sends a complete line. The
//! program reads one line with each command.

use std::collections::VecDeque;

use hh_text::CodePage;

use super::code::{
    APL_FROM_HOST, APL_TO_HOST, CORRESPONDENCE, EXTENDED_DECIMAL, OVERSTRIKES, Table,
};
use super::{Discipline, Ending, Reply};
use crate::terminal::telnet::{Event, Side, Telnet, binary, option};

/// The longest line of a terminal. The protocol ignores the other characters.
const LONGEST_LINE: usize = 512;
/// The number of lines after which the client must wait for the program.
const MOST_LINES: usize = 64;
/// The line that the program sends to get the attention of the operator. It is the character
/// `DEL`, three times. An interruption of the operator does not stop it.
const DELETE_LINE: [u8; 3] = [0xDF; 3];
/// The control character at the end of a transmission, in the code of a typewriter 2741. TCAM
/// sends it alone to start.
const END_OF_TRANSMISSION: u8 = 0x16;
/// The character `BACKSPACE` in the code of the typing element for APL. The first bit is the
/// parity.
const BACKSPACE: u8 = 0x5D;
/// The last characters after which a `BACKSPACE` does not start an overstrike.
const NO_OVERSTRIKE: [u8; 3] = [BACKSPACE, 0x3B, 0x7F];

const ASCII_BREAK: u8 = 0x03;
const ASCII_BACKSPACE: u8 = 0x08;
const ASCII_LINE_FEED: u8 = b'\n';
const ASCII_RETURN: u8 = b'\r';

/// The type of a terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Terminal {
    /// A teletype, which uses ASCII with even parity. The program gets the bits of each
    /// character in reverse sequence.
    #[default]
    Teletype,
    /// A typewriter 2741.
    Selectric(Code),
    /// A typewriter 2741 with the element for APL. The client is the program `rxvt4apl`.
    Apl,
}

/// The code of a typewriter 2741.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Code {
    /// The extended binary-coded decimal code.
    #[default]
    ExtendedDecimal,
    /// The correspondence code.
    Correspondence,
    /// The client uses the code of the program. There is no conversion.
    Unchanged,
}

/// The properties of a start-stop terminal.
#[derive(Clone, Debug)]
pub struct Options {
    /// The type of the terminal.
    pub terminal: Terminal,
    /// Change the lowercase letters of the operator to uppercase letters.
    pub is_uppercase: bool,
    /// The characters of the program that the terminal does not get.
    pub skipped_output: Vec<u8>,
    /// The characters of the operator that the program does not get.
    pub skipped_input: Vec<u8>,
    /// The client sends a backspace, and does not edit the line itself.
    pub edits: bool,
    /// The character Ctrl-C interrupts the program.
    pub has_break_key: bool,
    /// The characters that the program gets before each line.
    pub prefix: Vec<u8>,
    /// The characters that the program gets after each line.
    pub suffix: Vec<u8>,
    /// The character at the end of a line.
    pub line_end: u8,
    /// Send a line feed to an APL terminal after each carriage return.
    pub adds_line_feed: bool,
    /// Send a carriage return to the terminal after each line of the operator.
    pub returns_carriage: bool,
    /// Ask the client to send and to accept characters of eight bits.
    pub is_binary: bool,
    /// Remove a line feed after a carriage return of the operator.
    pub removes_line_feed: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            terminal: Terminal::default(),
            is_uppercase: false,
            skipped_output: Vec::new(),
            skipped_input: Vec::new(),
            edits: false,
            has_break_key: false,
            prefix: Vec::new(),
            suffix: Vec::new(),
            line_end: ASCII_RETURN,
            adds_line_feed: false,
            returns_carriage: false,
            is_binary: false,
            removes_line_feed: false,
        }
    }
}

/// Makes a table from a function.
///
/// - `convert`: the function.
fn table(convert: impl Fn(u8) -> u8) -> Table {
    std::array::from_fn(|byte| convert(byte as u8))
}

/// Returns the tables for the characters of the operator, and for the characters of the program.
///
/// - `options`: the properties of the terminal.
/// - `page`: the character sets.
fn tables(options: &Options, page: &CodePage) -> [Table; 2] {
    let letter = |byte: u8| if options.is_uppercase { byte.to_ascii_uppercase() } else { byte };
    let element = match options.terminal {
        Terminal::Teletype => {
            let input = |byte| {
                let character = letter(byte & 0x7F);
                let parity = (character.count_ones() as u8 & 1) << 7;
                (character | parity).reverse_bits()
            };
            return [table(input), table(|byte| byte.reverse_bits() & 0x7F)];
        }
        Terminal::Apl => {
            let input = |byte| APL_FROM_HOST[usize::from(letter(byte))];
            return [table(input), APL_TO_HOST];
        }
        Terminal::Selectric(Code::Unchanged) => return [table(letter), table(|byte| byte)],
        Terminal::Selectric(Code::ExtendedDecimal) => &EXTENDED_DECIMAL,
        Terminal::Selectric(Code::Correspondence) => &CORRESPONDENCE,
    };
    let input = |byte| {
        let mut character = [letter(byte & 0x7F)];
        page.encode(&mut character);
        element.from_guest[usize::from(character[0])]
    };
    let output = |byte| {
        let mut character = [element.to_guest[usize::from(byte)]];
        page.decode(&mut character);
        character[0] & 0x7F
    };
    [table(input), table(output)]
}

/// The position in the input after the character that ends a line. The Telnet protocol sends one
/// more character after each carriage return.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LineEnd {
    /// The last character did not end a line.
    #[default]
    No,
    /// The next character possibly belongs to the line.
    Open,
    /// The program has the line. It does not get the additional character, if this one is late.
    Closed,
}

/// The state of a start-stop line.
pub(super) struct StartStop {
    options: Options,
    /// Converts the characters of the operator.
    input: Table,
    /// Converts the characters of the program.
    output: Table,
    telnet: Telnet,
    /// The line that the operator types, in the character set of the client.
    line: Vec<u8>,
    end: LineEnd,
    /// The lines that the program did not read, in the code of the terminal.
    lines: VecDeque<Vec<u8>>,
    /// The operator interrupted the program.
    is_interrupted: bool,
    /// The last character of the program for an APL terminal.
    previous: u8,
    /// The next character of the program is at the same position as the previous one.
    is_overstrike: bool,
}

impl StartStop {
    /// Makes the state of a line.
    ///
    /// - `options`: the properties of the terminal.
    /// - `page`: the character sets.
    pub(super) fn new(options: Options, page: &CodePage) -> Self {
        let [input, output] = tables(&options, page);
        Self {
            options,
            input,
            output,
            telnet: Telnet::default(),
            line: Vec::new(),
            end: LineEnd::No,
            lines: VecDeque::new(),
            is_interrupted: false,
            previous: 0,
            is_overstrike: false,
        }
    }

    /// Adds a character of the operator.
    ///
    /// - `byte`: the character.
    fn add(&mut self, byte: u8) {
        let end = std::mem::take(&mut self.end);
        let is_follower =
            self.options.line_end == ASCII_RETURN && matches!(byte, ASCII_LINE_FEED | 0);
        match end {
            LineEnd::Open if is_follower => return self.complete(Some(byte)),
            LineEnd::Open => self.complete(None),
            LineEnd::Closed if is_follower => return,
            LineEnd::Closed | LineEnd::No => {}
        }
        if byte == ASCII_BREAK && self.options.has_break_key {
            self.interrupt();
        } else if self.options.edits && byte & 0x7F == ASCII_BACKSPACE {
            self.line.pop();
        } else if self.line.len() < LONGEST_LINE || byte == self.options.line_end {
            self.line.push(byte);
            if byte == self.options.line_end {
                self.end = LineEnd::Open;
            }
        }
    }

    /// Gives the line of the operator to the program.
    ///
    /// - `follower`: the character that the client sent after the end of the line.
    fn complete(&mut self, follower: Option<u8>) {
        let removes = self.options.removes_line_feed;
        let follower = follower.filter(|&byte| !(removes && byte == ASCII_LINE_FEED));
        self.line.extend(follower);
        let mut line = self.options.prefix.clone();
        for byte in self.line.drain(..) {
            if self.options.skipped_input.contains(&byte) {
                continue;
            }
            let overstrike = OVERSTRIKES.iter().find(|(character, _)| *character == byte);
            match overstrike {
                Some((_, [first, second])) if self.options.terminal == Terminal::Apl => {
                    line.extend([*first, BACKSPACE | 0x80, *second]);
                }
                _ => line.push(self.input[usize::from(byte)]),
            }
        }
        line.extend(&self.options.suffix);
        self.lines.push_back(line);
    }

    /// Interrupts the program. The operator does not want the old lines.
    fn interrupt(&mut self) {
        self.line.clear();
        self.lines.clear();
        self.is_interrupted = true;
    }

    /// Converts a character of the program for an APL terminal. Two characters at the same
    /// position are one character of the client.
    ///
    /// - `byte`: the character.
    /// - `text`: receives the characters for the client.
    fn convert_apl(&mut self, byte: u8, text: &mut Vec<u8>) {
        let is_backspace = byte & 0x7F == BACKSPACE;
        let character = self.output[usize::from(byte)];
        if std::mem::take(&mut self.is_overstrike) && !is_backspace {
            let pair = [self.previous.min(byte), self.previous.max(byte)];
            let overstrike = OVERSTRIKES.iter().rev().find(|(_, other)| *other == pair);
            text.push(overstrike.map_or(b'?', |(character, _)| *character));
            return;
        }
        if is_backspace && !NO_OVERSTRIKE.contains(&(self.previous & 0x7F)) {
            self.is_overstrike = true;
        } else {
            self.previous = byte;
        }
        text.push(character);
        if character == ASCII_RETURN && self.options.adds_line_feed {
            text.push(ASCII_LINE_FEED);
        }
    }
}

impl Discipline for StartStop {
    fn connect(&mut self) -> Vec<u8> {
        self.clear();
        self.telnet = Telnet::default();
        if self.options.is_binary {
            self.telnet.ask(Side::Client, option::BINARY);
            self.telnet.ask(Side::Server, option::BINARY);
        }
        self.telnet.take_output()
    }

    fn clear(&mut self) {
        self.line.clear();
        self.lines.clear();
        self.end = LineEnd::No;
        self.is_interrupted = false;
    }

    fn receive(&mut self, bytes: &[u8]) -> Vec<u8> {
        let old = self.lines.len();
        for event in self.telnet.receive(bytes) {
            match event {
                Event::Data(data) => data.into_iter().for_each(|byte| self.add(byte)),
                Event::Break => self.interrupt(),
                Event::EraseCharacter => drop(self.line.pop()),
                Event::EraseLine => self.line.clear(),
                _ => {}
            }
        }
        if self.end == LineEnd::Open {
            self.end = LineEnd::Closed;
            self.complete(None);
        }
        let mut answer = self.telnet.take_output();
        if self.options.returns_carriage && self.lines.len() > old {
            answer.push(ASCII_RETURN);
        }
        answer
    }

    fn is_full(&self) -> bool {
        self.lines.len() >= MOST_LINES
    }

    fn prepare(&mut self) -> Option<Ending> {
        let is_interrupted = std::mem::take(&mut self.is_interrupted);
        (is_interrupted || !self.lines.is_empty()).then_some(Ending::Complete)
    }

    fn read(&mut self) -> Option<Reply> {
        if std::mem::take(&mut self.is_interrupted) {
            return Some(Reply { data: Vec::new(), ending: Ending::Intervention });
        }
        self.lines.pop_front().map(|data| Reply { data, ending: Ending::Complete })
    }

    fn keep(&mut self, rest: &[u8]) {
        self.lines.push_front(rest.to_vec());
    }

    fn write(&mut self, data: &[u8]) -> Result<Vec<u8>, Ending> {
        if self.is_interrupted && data != DELETE_LINE {
            self.is_interrupted = false;
            return Err(Ending::Intervention);
        }
        if data == [END_OF_TRANSMISSION] && self.options.terminal != Terminal::Teletype {
            return Ok(vec![0]);
        }
        let mut text = Vec::with_capacity(data.len());
        for &byte in data {
            if self.options.skipped_output.contains(&byte) {
                continue;
            }
            if self.options.terminal == Terminal::Apl {
                self.convert_apl(byte, &mut text);
            } else {
                text.push(self.output[usize::from(byte)]);
            }
        }
        Ok(binary(&text))
    }
}
