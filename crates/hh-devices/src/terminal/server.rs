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

use hh_host::acceptor::Acceptor;
use hh_text::{CodePage, symbols};

use super::port::{Port, PortUser};
use super::session::{Place, Session, Wish, assembler};
use super::telnet;
use super::{Client, Logo, Terminal, TerminalKind, TerminalLine, TerminalOptions};
use crate::typewriter::Input;

/// The time in which the operator can read why the server rejected the client.
const REJECTION_TIME: Duration = Duration::from_secs(10);
/// The longest line of a typewriter. The server ignores the other characters.
const LONGEST_LINE: usize = 150;

/// Returns the value of a symbol such as `HOSTNAME`.
type SymbolValue = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The server to which the clients of the terminals connect.
pub struct TerminalServer {
    directory: Arc<Directory>,
    acceptor: Mutex<Option<Acceptor>>,
}

/// The data that all connections use.
pub(super) struct Directory {
    pub(super) page: &'static CodePage,
    terminals: Mutex<Vec<Weak<Terminal>>>,
    logo: Mutex<Arc<Logo>>,
    symbols: Box<SymbolValue>,
}

impl Directory {
    /// Makes the data that show a text on a terminal that has no device. The result is empty for
    /// a printer.
    ///
    /// - `kind`: the type of the terminal.
    /// - `text`: the text, which has one line.
    pub(super) fn note(&self, kind: TerminalKind, text: &str) -> Vec<u8> {
        let text = format!("HyperHyperion $(VERSION)\n{text}\n");
        match kind {
            TerminalKind::Printer => Vec::new(),
            TerminalKind::Typewriter => {
                telnet::text(symbols::resolve(&text, &*self.symbols).as_bytes())
            }
            TerminalKind::Display => {
                let logo = format!("@ALIGN LEFT\n{text}").parse::<Logo>().unwrap_or_default();
                telnet::record(&logo.screen(self.page, &*self.symbols))
            }
        }
    }
}

/// Locks a value that many threads use.
///
/// - `mutex`: the value.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
            let run = move || {
                let session = Session::new(stream);
                Connection { directory: &directory, session }.run();
            };
            if thread.spawn(run).is_err() {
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

    /// Opens an address for a device that uses the clients itself. The clients do not get a
    /// terminal of the configuration.
    ///
    /// - `address`: see [`Acceptor::bind`].
    /// - `note`: the line that the client sees first.
    /// - `user`: the device.
    pub fn open_port(
        &self,
        address: &str,
        note: String,
        user: Arc<dyn PortUser>,
    ) -> io::Result<Port> {
        Port::open(address, Arc::clone(&self.directory), note, user)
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

impl Wish {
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

/// The connection with one client, from its start to its end.
struct Connection<'a> {
    directory: &'a Directory,
    session: Session,
}

impl Connection<'_> {
    /// Gives a terminal to the client, and reads its data until the connection ends.
    fn run(mut self) {
        if let Ok(wish) = self.session.negotiate() {
            let client = self.session.client(&wish);
            match self.find_terminal(&wish, &client) {
                Some(terminal) => self.serve(terminal, &client, wish.kind),
                None => self.reject(&wish),
            }
        }
        self.session.stream.close();
    }

    /// Reserves a terminal for the client.
    ///
    /// - `wish`: the terminal that the client wants.
    /// - `client`: the client.
    fn find_terminal(&self, wish: &Wish, client: &Arc<Client>) -> Option<Arc<Terminal>> {
        let peer = self.session.stream.peer();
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
        let note = self.directory.note(wish.kind, &wish.to_string());
        if note.is_empty() || self.session.stream.write_all(&note).is_err() {
            return;
        }
        let limit = Instant::now() + REJECTION_TIME;
        while Instant::now() < limit && self.session.receive().is_ok() {}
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
    ///   it. The connection then ends.
    /// - `client`: the client.
    /// - `kind`: the type of the terminal.
    fn serve(&mut self, terminal: Arc<Terminal>, client: &Arc<Client>, kind: TerminalKind) {
        if client.send(&self.greeting(&terminal, kind)).is_ok() {
            terminal.connect(client);
        }
        let machine = Arc::downgrade(&terminal);
        drop(terminal);
        self.session.serve(client, assembler(kind, self.directory.page, LONGEST_LINE), |input| {
            // The displays do not have a function to interrupt the program.
            let is_possible = kind == TerminalKind::Typewriter || input != Input::Break;
            if let Some(terminal) = machine.upgrade().filter(|_| is_possible) {
                terminal.deliver(client, input);
            }
        });
        if let Some(terminal) = machine.upgrade() {
            terminal.disconnect(client);
        }
    }
}
