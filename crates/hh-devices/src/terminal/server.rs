// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The server to which the clients of the terminals connect.

use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use hh_host::acceptor::{Acceptor, Stream, is_temporary};
use hh_text::{CodePage, symbols};

use super::telnet::{self, Event, Side, Telnet, option};
use super::{Client, Logo, Terminal, TerminalKind, TerminalLine, TerminalOptions};
use crate::typewriter::Input;

/// The time in which a client must tell the type of its terminal.
const NEGOTIATION_LIMIT: Duration = Duration::from_secs(30);
/// The time in which the operator can read why the server rejected the client.
const REJECTION_TIME: Duration = Duration::from_secs(10);
/// The size of the largest data stream of a display terminal.
const LARGEST_RECORD: usize = 0x1_0000;
/// The longest line of a typewriter. The server ignores the other characters.
const LONGEST_LINE: usize = 150;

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

/// Returns the value of a symbol such as `HOSTNAME`.
type SymbolValue = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The server to which the clients of the terminals connect.
pub struct TerminalServer {
    directory: Arc<Directory>,
    acceptor: Mutex<Option<Acceptor>>,
}

/// The data that all connections use.
struct Directory {
    page: &'static CodePage,
    terminals: Mutex<Vec<Weak<Terminal>>>,
    logo: Mutex<Arc<Logo>>,
    symbols: Box<SymbolValue>,
}

/// Locks a value that many threads use.
///
/// - `mutex`: the value.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TerminalServer {
    /// Makes a server that does not accept clients yet.
    ///
    /// - `page`: the character sets.
    /// - `symbols`: returns the values of the symbols in the logo, such as `HOSTNAME`. The
    ///   server supplies the symbols for the terminal, such as `CCUU`.
    pub fn new(
        page: &'static CodePage,
        symbols: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let directory = Directory {
            page,
            terminals: Mutex::default(),
            logo: Mutex::default(),
            symbols: Box::new(symbols),
        };
        Self { directory: Arc::new(directory), acceptor: Mutex::new(None) }
    }

    /// Accepts clients at an address. If the server has a different address, it closes the old
    /// one. The result is the TCP port.
    ///
    /// - `address`: see [`Acceptor::bind`].
    pub fn open(&self, address: &str) -> io::Result<Option<u16>> {
        let mut acceptor = lock(&self.acceptor);
        *acceptor = None;
        let directory = Arc::clone(&self.directory);
        let new = Acceptor::bind(address, move |stream| {
            let directory = Arc::clone(&directory);
            let client = Arc::clone(&stream);
            let thread = thread::Builder::new().name("terminal".to_owned());
            if thread.spawn(move || Connection::new(&directory, stream).run()).is_err() {
                client.close();
            }
        })?;
        Ok(acceptor.insert(new).port())
    }

    /// Closes the address. The terminals keep their clients.
    pub fn close(&self) {
        *lock(&self.acceptor) = None;
    }

    /// Replaces the logo for the next clients.
    ///
    /// - `logo`: the logo.
    pub fn set_logo(&self, logo: Logo) {
        *lock(&self.directory.logo) = Arc::new(logo);
    }

    /// Adds a terminal. The server removes it when the last user drops the result.
    ///
    /// - `options`: the properties.
    /// - `line`: the connection to the machine.
    pub fn add(&self, options: TerminalOptions, line: Box<dyn TerminalLine>) -> Arc<Terminal> {
        let terminal = Arc::new(Terminal::new(options, self.directory.page, line));
        let mut terminals = lock(&self.directory.terminals);
        terminals.retain(|terminal| terminal.strong_count() > 0);
        terminals.push(Arc::downgrade(&terminal));
        terminal
    }
}

/// The terminal that a client wants.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Wish {
    kind: TerminalKind,
    has_extended_attributes: bool,
    place: Place,
}

/// The part of the terminal type after the character `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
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

    /// Returns true if the configuration of a terminal agrees with the wish.
    ///
    /// - `terminal`: the terminal.
    /// - `peer`: the address of the client.
    fn accepts(&self, terminal: &Terminal, peer: Option<IpAddr>) -> bool {
        let options = terminal.options();
        let is_place = match &self.place {
            Place::Any => options.group.is_empty(),
            Place::Group(group) => options.group.eq_ignore_ascii_case(group),
            Place::Device(number) => {
                terminal.line.numbers().is_some_and(|numbers| numbers.device == *number)
            }
        };
        options.kind == self.kind && is_place && options.filter.permits(peer)
    }
}

impl fmt::Display for Wish {
    /// Writes the message for a client that did not get a terminal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let types = match self.kind {
            TerminalKind::Display => "3270",
            TerminalKind::Printer => "3287",
            TerminalKind::Typewriter => "1052 or 3215",
        };
        match &self.place {
            Place::Any => write!(f, "No {types} device is available"),
            Place::Group(group) => {
                write!(f, "No {types} device is available in the group {group}")
            }
            Place::Device(number) => write!(f, "The device {number:04X} is not available"),
        }
    }
}

/// The reason to end a connection.
struct End;

impl From<io::Error> for End {
    fn from(_: io::Error) -> Self {
        Self
    }
}

/// The connection with one client, from its start to its end.
struct Connection<'a> {
    directory: &'a Directory,
    stream: Arc<dyn Stream>,
    telnet: Telnet,
}

impl<'a> Connection<'a> {
    /// Prepares a connection.
    ///
    /// - `directory`: the data of the server.
    /// - `stream`: the connection.
    fn new(directory: &'a Directory, stream: Arc<dyn Stream>) -> Self {
        Self { directory, stream, telnet: Telnet::default() }
    }

    /// Gives a terminal to the client, and reads its data until the connection ends.
    fn run(mut self) {
        // The connection also operates without these properties.
        let _ = self.stream.make_interactive();
        if let Ok(wish) = self.negotiate() {
            let client = Arc::new(Client {
                stream: Arc::clone(&self.stream),
                writing: Mutex::default(),
                has_extended_attributes: wish.has_extended_attributes,
            });
            match self.find_terminal(&wish, &client) {
                Some(terminal) => self.serve(terminal, &client, wish.kind),
                None => self.reject(&wish),
            }
        }
        self.stream.close();
    }

    /// Reads data of the client, and returns the events. The list is empty if there are no data
    /// for a short time.
    fn receive(&mut self) -> Result<Vec<Event>, End> {
        let mut bytes = [0; 0x1000];
        match self.stream.read(&mut bytes) {
            Ok(0) => Err(End),
            Ok(count) => Ok(self.telnet.receive(&bytes[..count])),
            Err(error) if is_temporary(&error) => Ok(Vec::new()),
            Err(_) => Err(End),
        }
    }

    /// Finds the type of the terminal.
    fn negotiate(&mut self) -> Result<Wish, End> {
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

    /// Reserves a terminal for the client.
    ///
    /// - `wish`: the terminal that the client wants.
    /// - `client`: the client.
    fn find_terminal(&self, wish: &Wish, client: &Arc<Client>) -> Option<Arc<Terminal>> {
        let peer = self.stream.peer();
        let terminals = lock(&self.directory.terminals);
        terminals
            .iter()
            .filter_map(Weak::upgrade)
            .find(|terminal| wish.accepts(terminal, peer) && terminal.reserve(client))
    }

    /// Tells the operator why there is no terminal, and waits until the operator can read it.
    ///
    /// - `wish`: the terminal that the client wanted.
    fn reject(&mut self, wish: &Wish) {
        let message = match wish.kind {
            TerminalKind::Printer => return,
            TerminalKind::Typewriter => telnet::text(format!("{wish}\n").as_bytes()),
            TerminalKind::Display => {
                let logo = format!("@ALIGN LEFT\nHyperHyperion $(VERSION)\n{wish}");
                let logo = logo.parse::<Logo>().unwrap_or_default();
                telnet::record(&logo.screen(self.directory.page, &*self.directory.symbols))
            }
        };
        if self.stream.write_all(&message).is_err() {
            return;
        }
        let limit = Instant::now() + REJECTION_TIME;
        while Instant::now() < limit && self.receive().is_ok() {}
    }

    /// Makes the first data for a client.
    ///
    /// - `terminal`: the terminal of the client.
    /// - `kind`: the type of the terminal.
    fn greeting(&self, terminal: &Terminal, kind: TerminalKind) -> Vec<u8> {
        let numbers = terminal.line.numbers();
        let value = |name: &str| {
            let Some(numbers) = numbers else { return (self.directory.symbols)(name) };
            Some(match name {
                "CCUU" | "DEVN" => format!("{:04X}", numbers.device),
                "ccuu" => format!("{:04x}", numbers.device),
                "CUU" => format!("{:03X}", numbers.device),
                "cuu" => format!("{:03x}", numbers.device),
                "SUBCHAN" => format!("{:04X}", numbers.subchannel),
                "CSS" => numbers.set.to_string(),
                _ => return (self.directory.symbols)(name),
            })
        };
        match kind {
            TerminalKind::Printer => Vec::new(),
            TerminalKind::Display => {
                let logo = Arc::clone(&lock(&self.directory.logo));
                telnet::record(&logo.screen(self.directory.page, &value))
            }
            TerminalKind::Typewriter => {
                let text = "HyperHyperion $(VERSION)\nThis terminal is the device $(CCUU)\n";
                telnet::text(symbols::resolve(text, value).as_bytes())
            }
        }
    }

    /// Connects the client to its terminal until the connection ends.
    ///
    /// - `terminal`: the terminal. The thread must not keep it, because the machine can remove
    ///   it.
    /// - `client`: the client.
    /// - `kind`: the type of the terminal.
    fn serve(&mut self, terminal: Arc<Terminal>, client: &Arc<Client>, kind: TerminalKind) {
        let mut assembler: Box<dyn Assembler> = match kind {
            TerminalKind::Typewriter => {
                Box::new(LineAssembler { line: Vec::new(), page: self.directory.page })
            }
            _ => Box::new(RecordAssembler(Vec::new())),
        };
        if client.send(&self.greeting(&terminal, kind)).is_ok() {
            terminal.connect(client);
        }
        let machine = Arc::downgrade(&terminal);
        drop(terminal);
        while let Ok(events) = self.receive() {
            let Some(terminal) = machine.upgrade() else { return };
            let is_correct = self.handle(events, assembler.as_mut(), &terminal, client);
            if is_correct.is_err() {
                break;
            }
        }
        if let Some(terminal) = machine.upgrade() {
            terminal.disconnect(client);
        }
    }

    /// Gives the data of the client to the terminal.
    ///
    /// - `events`: the events of the protocol.
    /// - `assembler`: makes the input from the events.
    /// - `terminal`: the terminal.
    /// - `client`: the client.
    fn handle(
        &mut self,
        events: Vec<Event>,
        assembler: &mut dyn Assembler,
        terminal: &Terminal,
        client: &Arc<Client>,
    ) -> Result<(), End> {
        let answer = self.telnet.take_output();
        if !answer.is_empty() {
            client.send(&answer)?;
        }
        for event in events {
            assembler.add(event, &mut |input| terminal.deliver(client, input))?;
        }
        Ok(())
    }
}

/// Makes the input of the program from the events of the protocol.
trait Assembler {
    /// Adds an event.
    ///
    /// - `event`: the event.
    /// - `deliver`: gets each complete input.
    fn add(&mut self, event: Event, deliver: &mut dyn FnMut(Input)) -> Result<(), End>;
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
            _ => {}
        }
        Ok(())
    }
}

/// Makes the lines of typewriters.
struct LineAssembler {
    line: Vec<u8>,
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
                        _ if self.line.len() < LONGEST_LINE => self.line.push(byte),
                        _ if byte == b'\r' => self.line[LONGEST_LINE - 1] = byte,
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
