// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The part of a connection that is the same for the terminals of the configuration and for the
//! devices that have a port of their own.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hh_host::acceptor::{Stream, is_temporary};
use hh_text::CodePage;

use super::telnet::{Event, Side, Telnet, option};
use super::{Client, TerminalKind};
use crate::typewriter::Input;

/// The time in which a client must tell the type of its terminal.
const NEGOTIATION_LIMIT: Duration = Duration::from_secs(30);
/// The size of the largest data stream of a display terminal.
const LARGEST_RECORD: usize = 0x1_0000;

/// The display terminals, and if they have extended attributes.
const DISPLAYS: [(&str, bool); 20] = [
    ("IBM-DYNAMIC", true),
    ("IBM-3179-2", false),
    ("IBM-3180-2", false),
    ("IBM-3277-2", false),
    ("IBM-3278-2", false),
    ("IBM-3278-3", false),
    ("IBM-3278-4", false),
    ("IBM-3278-5", false),
    ("IBM-3278-2-E", true),
    ("IBM-3278-3-E", true),
    ("IBM-3278-4-E", true),
    ("IBM-3278-5-E", true),
    ("IBM-3279-2", false),
    ("IBM-3279-3", false),
    ("IBM-3279-4", false),
    ("IBM-3279-5", false),
    ("IBM-3279-2-E", true),
    ("IBM-3279-3-E", true),
    ("IBM-3279-4-E", true),
    ("IBM-3279-5-E", true),
];
/// The printer.
const PRINTER: &str = "IBM-3287-1";

/// The terminal that a client wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wish {
    pub(super) kind: TerminalKind,
    pub(super) has_extended_attributes: bool,
    pub(super) place: Place,
}

/// The part of the terminal type after the character `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The client does not have this part.
    Any,
    /// The number of a device.
    Device(u16),
    /// The name of a group.
    Group(String),
}

impl Wish {
    /// Reads the terminal type of a client. The result is `None` if the emulator does not have
    /// the type.
    ///
    /// - `name`: the type, such as `IBM-3278-2@01F`.
    fn parse(name: &str) -> Option<Self> {
        let (name, place) = match name.split_once('@') {
            None => (name, Place::Any),
            Some((name, place)) => (
                name,
                u16::from_str_radix(place, 16)
                    .map_or_else(|_| Place::Group(place.to_owned()), Place::Device),
            ),
        };
        let wish = |kind, has_extended_attributes| Self { kind, has_extended_attributes, place };
        let is_terminal = name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("IBM-"));
        if !is_terminal {
            return Some(wish(TerminalKind::Typewriter, false));
        }
        if name.eq_ignore_ascii_case(PRINTER) {
            return Some(wish(TerminalKind::Printer, false));
        }
        let display = DISPLAYS.iter().find(|display| display.0.eq_ignore_ascii_case(name))?;
        Some(wish(TerminalKind::Display, display.1))
    }
}

/// The reason to end a connection.
pub(super) struct End;

impl From<io::Error> for End {
    fn from(_: io::Error) -> Self {
        Self
    }
}

/// The connection with a client, and the state of its protocol.
pub(super) struct Session {
    pub(super) stream: Arc<dyn Stream>,
    telnet: Telnet,
}

impl Session {
    /// Prepares a connection.
    ///
    /// - `stream`: the connection.
    pub(super) fn new(stream: Arc<dyn Stream>) -> Self {
        // The connection also operates without these properties.
        let _ = stream.make_interactive();
        Self { stream, telnet: Telnet::default() }
    }

    /// Returns the client, to which many threads can write.
    ///
    /// - `wish`: the terminal of the client.
    pub(super) fn client(&self, wish: &Wish) -> Arc<Client> {
        Arc::new(Client {
            stream: Arc::clone(&self.stream),
            writing: Mutex::default(),
            has_extended_attributes: wish.has_extended_attributes,
        })
    }

    /// Reads data of the client, and returns the events. The list is empty if there are no data
    /// for a short time.
    pub(super) fn receive(&mut self) -> Result<Vec<Event>, End> {
        let mut bytes = [0; 0x1000];
        match self.stream.read(&mut bytes) {
            Ok(0) => Err(End),
            Ok(count) => Ok(self.telnet.receive(&bytes[..count])),
            Err(error) if is_temporary(&error) => Ok(Vec::new()),
            Err(_) => Err(End),
        }
    }

    /// Finds the type of the terminal.
    pub(super) fn negotiate(&mut self) -> Result<Wish, End> {
        let limit = Instant::now() + NEGOTIATION_LIMIT;
        let mut rejected = Vec::new();
        self.telnet.ask(Side::Client, option::TERMINAL_TYPE);
        while Instant::now() < limit {
            self.stream.write_all(&self.telnet.take_output())?;
            for event in self.receive()? {
                match event {
                    Event::HasType => self.telnet.ask_for_type(),
                    Event::Refused(option::TERMINAL_TYPE) => return Err(End),
                    Event::Type(name) => {
                        if let Some(wish) = Wish::parse(&name) {
                            self.select_mode(wish.kind)?;
                            return Ok(wish);
                        }
                        // The client can have more types. After the last one, it starts again.
                        if rejected.contains(&name) {
                            return Err(End);
                        }
                        rejected.push(name);
                        self.telnet.ask_for_type();
                    }
                    _ => {}
                }
            }
        }
        Err(End)
    }

    /// Asks for the options that a type of terminal uses.
    ///
    /// - `kind`: the type.
    fn select_mode(&mut self, kind: TerminalKind) -> io::Result<()> {
        if kind == TerminalKind::Typewriter {
            // A client that shows the characters itself sends complete lines.
            self.telnet.ask(Side::Client, option::ECHO);
        } else {
            for option in [option::BINARY, option::END_OF_RECORD] {
                self.telnet.ask(Side::Server, option);
                self.telnet.ask(Side::Client, option);
            }
        }
        self.stream.write_all(&self.telnet.take_output())
    }

    /// Reads the data of the client until the connection ends.
    ///
    /// - `client`: the client.
    /// - `assembler`: makes the input from the events.
    /// - `deliver`: gets each complete input.
    pub(super) fn serve(
        &mut self,
        client: &Client,
        mut assembler: Box<dyn Assembler>,
        mut deliver: impl FnMut(Input),
    ) {
        let mut handle = || {
            let events = self.receive()?;
            let answer = self.telnet.take_output();
            if !answer.is_empty() {
                client.send(&answer)?;
            }
            events.into_iter().try_for_each(|event| assembler.add(event, &mut deliver))
        };
        while handle().is_ok() {}
    }
}

/// Makes the input of the program from the events of the protocol.
pub(super) trait Assembler {
    /// Adds an event.
    ///
    /// - `event`: the event.
    /// - `deliver`: gets each complete input.
    fn add(&mut self, event: Event, deliver: &mut dyn FnMut(Input)) -> Result<(), End>;
}

/// Makes the object that assembles the input of a terminal.
///
/// - `kind`: the type of the terminal.
/// - `page`: the character sets.
/// - `limit`: the longest line of a typewriter.
pub(super) fn assembler(
    kind: TerminalKind,
    page: &'static CodePage,
    limit: usize,
) -> Box<dyn Assembler> {
    match kind {
        TerminalKind::Typewriter => Box::new(LineAssembler { line: Vec::new(), limit, page }),
        _ => Box::new(RecordAssembler(Vec::new())),
    }
}

/// Makes the records of display terminals and printers.
struct RecordAssembler(Vec<u8>);

impl Assembler for RecordAssembler {
    fn add(&mut self, event: Event, deliver: &mut dyn FnMut(Input)) -> Result<(), End> {
        match event {
            Event::Data(data) if self.0.len() + data.len() > LARGEST_RECORD => return Err(End),
            Event::Data(data) => self.0.extend(data),
            Event::EndOfRecord if !self.0.is_empty() => {
                deliver(Input::Data(std::mem::take(&mut self.0)));
            }
            // The terminal cannot operate without these options.
            Event::Refused(option::BINARY | option::END_OF_RECORD) => return Err(End),
            Event::Break => {
                self.0.clear();
                deliver(Input::Break);
            }
            _ => {}
        }
        Ok(())
    }
}

/// Makes the lines of typewriters.
struct LineAssembler {
    line: Vec<u8>,
    /// The longest line. The object ignores the other characters.
    limit: usize,
    page: &'static CodePage,
}

impl Assembler for LineAssembler {
    fn add(&mut self, event: Event, deliver: &mut dyn FnMut(Input)) -> Result<(), End> {
        match event {
            Event::Data(data) => {
                for byte in data {
                    match (self.line.last(), byte) {
                        (Some(b'\r'), b'\n') => {
                            self.line.pop();
                            self.page.encode(&mut self.line);
                            deliver(Input::Data(std::mem::take(&mut self.line)));
                        }
                        // The cursor goes to the start of the line, and the operator types the
                        // line again.
                        (Some(b'\r'), b'\0') => self.line.clear(),
                        _ if self.line.len() < self.limit => self.line.push(byte),
                        _ if byte == b'\r' => self.line[self.limit - 1] = byte,
                        _ => {}
                    }
                }
            }
            Event::Break => {
                self.line.clear();
                deliver(Input::Break);
            }
            Event::EraseCharacter => drop(self.line.pop()),
            Event::EraseLine => self.line.clear(),
            _ => {}
        }
        Ok(())
    }
}
