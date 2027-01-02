// SPDX-License-Identifier: QPL-1.0

//! The Telnet protocol, without the connection.
//!
//! [`Telnet`] gets the bytes of the client and makes a list of [`Event`]s. It also makes the
//! bytes that the program must send to the client.

/// The options of the protocol that the emulator uses.
pub(crate) mod option {
    /// Each byte is data, and not text.
    pub const BINARY: u8 = 0;
    /// The side shows the characters that the other side sent.
    pub const ECHO: u8 = 1;
    /// The client tells the type of the terminal.
    pub const TERMINAL_TYPE: u8 = 24;
    /// The side puts a mark at the end of each record.
    pub const END_OF_RECORD: u8 = 25;
}

/// The codes after [`code::COMMAND`].
mod code {
    /// The next byte is a command. Two of these bytes are one byte of data.
    pub const COMMAND: u8 = 255;
    pub const DONT: u8 = 254;
    pub const DO: u8 = 253;
    pub const WONT: u8 = 252;
    pub const WILL: u8 = 251;
    /// The start of the data of an option.
    pub const START: u8 = 250;
    pub const ERASE_LINE: u8 = 248;
    pub const ERASE_CHARACTER: u8 = 247;
    pub const INTERRUPT: u8 = 244;
    pub const BREAK: u8 = 243;
    /// The end of the data of an option.
    pub const STOP: u8 = 240;
    pub const END_OF_RECORD: u8 = 239;
}

/// The first byte of the data for the terminal type: the client tells the type.
const TYPE_IS: u8 = 0;
/// The first byte of the data for the terminal type: the server asks for the type.
const TYPE_SEND: u8 = 1;
/// The largest number of bytes for an option. The protocol ignores the other bytes.
const LONGEST_OPTION_DATA: usize = 64;

/// One of the two sides of the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// The emulator.
    Server,
    /// The program that the operator uses.
    Client,
}

/// The state of an option on one side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Off,
    /// The emulator asked for the option. The client did not answer.
    Asked,
    On,
}

/// Something that the client sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// Data for the terminal.
    Data(Vec<u8>),
    /// The end of a record.
    EndOfRecord,
    /// The operator wants to interrupt the program.
    Break,
    /// Remove the last character.
    EraseCharacter,
    /// Remove all characters of the line.
    EraseLine,
    /// The client accepts to tell its type.
    HasType,
    /// The type of the terminal, such as `IBM-3278-2`.
    Type(String),
    /// The client does not accept an option, or it ended the option.
    Refused(u8),
}

/// The position in the data of the client.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Position {
    #[default]
    Data,
    /// After a byte that starts a command.
    Command,
    /// After `WILL`, `WONT`, `DO` or `DONT`, which the value contains.
    Option(u8),
    /// In the data of an option.
    OptionData,
    /// In the data of an option, after a byte that starts a command.
    OptionCommand,
}

/// The state of the protocol for one connection.
#[derive(Default)]
pub(crate) struct Telnet {
    position: Position,
    server: [Mode; 32],
    client: [Mode; 32],
    /// The option and its data.
    option_data: Vec<u8>,
    output: Vec<u8>,
}

impl Telnet {
    /// Returns the bytes for the client, and removes them.
    pub(crate) fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    /// Returns the state of an option. It is `None` if the emulator does not have the option.
    ///
    /// - `side`: the side that does the function of the option.
    /// - `option`: the option.
    fn mode(&mut self, side: Side, option: u8) -> Option<&mut Mode> {
        use option::{BINARY, ECHO, END_OF_RECORD, TERMINAL_TYPE};
        let is_known = match side {
            Side::Server => matches!(option, BINARY | END_OF_RECORD),
            Side::Client => matches!(option, BINARY | ECHO | END_OF_RECORD | TERMINAL_TYPE),
        };
        let modes = match side {
            Side::Server => &mut self.server,
            Side::Client => &mut self.client,
        };
        is_known.then(|| &mut modes[usize::from(option)])
    }

    /// Tells the client to use an option, or asks it to accept the option.
    ///
    /// - `side`: the side that does the function of the option.
    /// - `option`: the option.
    pub(crate) fn ask(&mut self, side: Side, option: u8) {
        if let Some(mode @ Mode::Off) = self.mode(side, option) {
            *mode = Mode::Asked;
            self.answer(side, option, true);
        }
    }

    /// Asks the client for the type of the terminal. If the client has many types, each request
    /// gets the next one.
    pub(crate) fn ask_for_type(&mut self) {
        let request = [
            code::COMMAND,
            code::START,
            option::TERMINAL_TYPE,
            TYPE_SEND,
            code::COMMAND,
            code::STOP,
        ];
        self.output.extend(request);
    }

    /// Writes a command for an option.
    ///
    /// - `side`: the side that does the function of the option.
    /// - `option`: the option.
    /// - `is_on`: start to use the option.
    fn answer(&mut self, side: Side, option: u8, is_on: bool) {
        let command = match (side, is_on) {
            (Side::Server, true) => code::WILL,
            (Side::Server, false) => code::WONT,
            (Side::Client, true) => code::DO,
            (Side::Client, false) => code::DONT,
        };
        self.output.extend([code::COMMAND, command, option]);
    }

    /// Does a command of the client for an option. An answer is only necessary if the command
    /// changes the state. Without this rule, the two sides would answer without an end.
    ///
    /// - `command`: the command.
    /// - `option`: the option.
    fn negotiate(&mut self, command: u8, option: u8) -> Option<Event> {
        let side =
            if matches!(command, code::DO | code::DONT) { Side::Server } else { Side::Client };
        let is_on = matches!(command, code::DO | code::WILL);
        let Some(mode) = self.mode(side, option) else {
            if is_on {
                self.answer(side, option, false);
            }
            return None;
        };
        let old = std::mem::replace(mode, if is_on { Mode::On } else { Mode::Off });
        if (is_on && old == Mode::Off) || (!is_on && old == Mode::On) {
            self.answer(side, option, is_on);
        }
        match (is_on, old) {
            (false, Mode::Asked | Mode::On) => Some(Event::Refused(option)),
            (true, Mode::Off | Mode::Asked) if option == option::TERMINAL_TYPE => {
                Some(Event::HasType)
            }
            _ => None,
        }
    }

    /// Reads bytes of the client.
    ///
    /// - `bytes`: the bytes.
    pub(crate) fn receive(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Events::default();
        for &byte in bytes {
            self.position = match self.position {
                Position::Data if byte == code::COMMAND => Position::Command,
                Position::Data => {
                    events.data.push(byte);
                    Position::Data
                }
                Position::Command => self.command(byte, &mut events),
                Position::Option(command) => {
                    events.all_from(self.negotiate(command, byte));
                    Position::Data
                }
                Position::OptionData if byte == code::COMMAND => Position::OptionCommand,
                Position::OptionData => {
                    self.keep_option_data(byte);
                    Position::OptionData
                }
                Position::OptionCommand if byte == code::COMMAND => {
                    self.keep_option_data(byte);
                    Position::OptionData
                }
                // All other commands end the data.
                Position::OptionCommand => {
                    events.all_from(self.terminal_type());
                    Position::Data
                }
            };
        }
        events.finish()
    }

    /// Does the command after [`code::COMMAND`], and returns the new position.
    ///
    /// - `byte`: the command.
    /// - `events`: the list for the event.
    fn command(&mut self, byte: u8, events: &mut Events) -> Position {
        match byte {
            code::COMMAND => events.data.push(byte),
            code::WILL | code::WONT | code::DO | code::DONT => return Position::Option(byte),
            code::START => {
                self.option_data.clear();
                return Position::OptionData;
            }
            code::END_OF_RECORD => events.add(Event::EndOfRecord),
            code::BREAK | code::INTERRUPT => events.add(Event::Break),
            code::ERASE_CHARACTER => events.add(Event::EraseCharacter),
            code::ERASE_LINE => events.add(Event::EraseLine),
            _ => {}
        }
        Position::Data
    }

    /// Adds a byte to the data of an option.
    ///
    /// - `byte`: the byte.
    fn keep_option_data(&mut self, byte: u8) {
        if self.option_data.len() < LONGEST_OPTION_DATA {
            self.option_data.push(byte);
        }
    }

    /// Returns the terminal type that the data of an option contain.
    fn terminal_type(&self) -> Option<Event> {
        let name = self.option_data.strip_prefix(&[option::TERMINAL_TYPE, TYPE_IS])?;
        Some(Event::Type(String::from_utf8_lossy(name).into_owned()))
    }
}

/// A list of events.
#[derive(Default)]
struct Events {
    list: Vec<Event>,
    /// The data after the last event.
    data: Vec<u8>,
}

impl Events {
    /// Adds the data to the list, and then an event.
    ///
    /// - `event`: the event.
    fn add(&mut self, event: Event) {
        self.add_data();
        self.list.push(event);
    }

    /// Adds an event, if there is one.
    ///
    /// - `event`: the event.
    fn all_from(&mut self, event: Option<Event>) {
        if let Some(event) = event {
            self.add(event);
        }
    }

    /// Adds the data to the list.
    fn add_data(&mut self) {
        if !self.data.is_empty() {
            self.list.push(Event::Data(std::mem::take(&mut self.data)));
        }
    }

    /// Returns the list.
    fn finish(mut self) -> Vec<Event> {
        self.add_data();
        self.list
    }
}

/// Makes the bytes for a record of binary data.
///
/// - `data`: the data.
pub(crate) fn record(data: &[u8]) -> Vec<u8> {
    let mut bytes = binary(data);
    bytes.extend([code::COMMAND, code::END_OF_RECORD]);
    bytes
}

/// Makes the bytes for a part of a record of binary data.
///
/// - `data`: the data.
pub(crate) fn binary(data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() + data.len() / 16 + 2);
    for part in data.split_inclusive(|&byte| byte == code::COMMAND) {
        bytes.extend(part);
        if part.ends_with(&[code::COMMAND]) {
            bytes.push(code::COMMAND);
        }
    }
    bytes
}

/// Makes the bytes for text. In the protocol, a new line has two characters.
///
/// - `text`: the text.
pub(crate) fn text(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + 2);
    for &byte in text {
        match byte {
            b'\n' => bytes.extend(b"\r\n"),
            b'\r' => bytes.extend(b"\r\0"),
            code::COMMAND => bytes.extend([byte, byte]),
            _ => bytes.push(byte),
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_and_commands_can_be_in_many_parts() {
        let bytes = b"ab\xFF\xFFc\xFF\xEF\xFF\xF3d\xFF\xF1\xFF\xF7\xFF\xF8";
        let expected = [
            Event::Data(b"ab\xFFc".to_vec()),
            Event::EndOfRecord,
            Event::Break,
            Event::Data(b"d".to_vec()),
            Event::EraseCharacter,
            Event::EraseLine,
        ];
        assert_eq!(Telnet::default().receive(bytes), expected);
        let mut telnet = Telnet::default();
        let parts = bytes.iter().flat_map(|&byte| telnet.receive(&[byte])).collect::<Vec<_>>();
        assert_eq!(parts.len(), expected.len() + 3);
        assert!(telnet.take_output().is_empty());
    }

    #[test]
    fn the_client_tells_its_type() {
        let mut telnet = Telnet::default();
        telnet.ask(Side::Client, option::TERMINAL_TYPE);
        telnet.ask(Side::Client, option::TERMINAL_TYPE);
        assert_eq!(telnet.take_output(), [255, 253, 24]);
        assert_eq!(telnet.receive(&[255, 251, 24]), [Event::HasType]);
        telnet.ask_for_type();
        assert_eq!(telnet.take_output(), [255, 250, 24, 1, 255, 240]);
        let events = telnet.receive(b"\xFF\xFA\x18\x00VT100\xFF\xF0x");
        assert_eq!(events, [Event::Type("VT100".to_owned()), Event::Data(b"x".to_vec())]);
        assert_eq!(telnet.receive(&[255, 252, 24]), [Event::Refused(24)]);
        assert_eq!(telnet.take_output(), [255, 254, 24]);
    }

    #[test]
    fn the_server_answers_only_changes() {
        let mut telnet = Telnet::default();
        // The emulator has no window size, and it does not tell its type.
        telnet.receive(&[255, 251, 31, 255, 253, 24, 255, 252, 31, 255, 254, 24]);
        assert_eq!(telnet.take_output(), [255, 254, 31, 255, 252, 24]);
        telnet.receive(&[255, 253, 0, 255, 253, 0]);
        assert_eq!(telnet.take_output(), [255, 251, 0]);
        telnet.ask(Side::Server, option::BINARY);
        assert!(telnet.take_output().is_empty());
        telnet.ask(Side::Server, option::END_OF_RECORD);
        assert_eq!(telnet.receive(&[255, 254, 25]), [Event::Refused(25)]);
        assert_eq!(telnet.take_output(), [255, 251, 25]);
    }

    #[test]
    fn output_has_marks() {
        assert_eq!(record(&[1, 255, 2, 255]), [1, 255, 255, 2, 255, 255, 255, 239]);
        assert_eq!(record(&[]), [255, 239]);
        assert_eq!(text(b"a\n\r\xFF"), b"a\r\n\r\0\xFF\xFF");
    }
}
