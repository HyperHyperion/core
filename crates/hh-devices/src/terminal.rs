// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Terminals that the operators and the users connect through a network.
//!
//! A [`TerminalServer`] accepts the connections. It finds a [`Terminal`] of the configuration
//! that has the correct type and no other client.

pub mod data_stream;
mod logo;
mod port;
mod server;
mod session;
pub(crate) mod telnet;

pub use logo::Logo;
pub use port::{Caller, Port, PortUser};
pub use server::TerminalServer;

use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hh_host::acceptor::Stream;
use hh_text::CodePage;

use crate::typewriter::{Input, LineLost, Typewriter};

/// The time before the terminal asks for attention again.
const RETRY_INTERVAL: Duration = Duration::from_millis(10);

/// The type of a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKind {
    /// A 3270 display.
    Display,
    /// A 3287 printer.
    Printer,
    /// A typewriter, which reads and prints lines of text.
    Typewriter,
}

/// The clients that can use a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressFilter {
    /// The address of the client, after the program applies the mask.
    pub address: Ipv4Addr,
    /// The bits of the address that must be the same.
    pub mask: Ipv4Addr,
}

impl Default for AddressFilter {
    /// Permits all clients.
    fn default() -> Self {
        Self { address: Ipv4Addr::UNSPECIFIED, mask: Ipv4Addr::UNSPECIFIED }
    }
}

impl AddressFilter {
    /// Returns true if a client can use the terminal.
    ///
    /// - `client`: the address of the client. It is `None` for a socket with a path.
    fn permits(&self, client: Option<IpAddr>) -> bool {
        match client {
            Some(IpAddr::V4(client)) => client & self.mask == self.address,
            _ => *self == Self::default(),
        }
    }
}

/// The properties of a terminal in the configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalOptions {
    /// The type.
    pub kind: TerminalKind,
    /// The name of a group of terminals. A client must ask for the group. It is empty if the
    /// terminal is not in a group.
    pub group: String,
    /// The clients that can use the terminal.
    pub filter: AddressFilter,
    /// A typewriter tells the operator when the program waits for a line.
    pub prompts: bool,
}

/// The numbers of a terminal in the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalNumbers {
    /// The subchannel set, or the channel set.
    pub set: u8,
    /// The device number.
    pub device: u16,
    /// The subchannel number.
    pub subchannel: u16,
}

/// A condition that a terminal reports to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// A client connected.
    Ready,
    /// The operator sent data.
    Attention,
    /// The operator wants to interrupt the program.
    Break,
}

/// The connection of a terminal to the machine.
pub trait TerminalLine: Send + Sync {
    /// Returns the numbers. It is `None` if the terminal is not part of the machine.
    fn numbers(&self) -> Option<TerminalNumbers>;

    /// Reports a condition. It returns false if the terminal must try again later.
    ///
    /// - `signal`: the condition.
    fn report(&self, signal: Signal) -> bool;
}

/// A connection with a client.
pub(crate) struct Client {
    stream: Arc<dyn Stream>,
    /// Only one thread at a time can write.
    writing: Mutex<()>,
    /// The terminal has colors and other extended attributes.
    has_extended_attributes: bool,
}

impl Client {
    /// Sends bytes.
    ///
    /// - `bytes`: the bytes, after the conversion for the Telnet protocol.
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.stream.write_all(bytes)
    }
}

/// The state of a terminal.
#[derive(Default)]
struct State {
    client: Option<Arc<Client>>,
    /// The client got its first screen. The program can use the terminal.
    is_ready: bool,
    /// A channel program uses the terminal.
    is_in_use: bool,
    /// Input for which the terminal asked for attention.
    input: Option<Input>,
    /// Input for which the terminal did not ask for attention. The client waits until the
    /// program can accept it.
    arrival: Option<Input>,
}

/// A terminal of the configuration.
pub struct Terminal {
    options: TerminalOptions,
    page: &'static CodePage,
    line: Box<dyn TerminalLine>,
    state: Mutex<State>,
    /// A notification tells that the state changed.
    changed: Condvar,
}

impl Terminal {
    /// Makes a terminal without a client.
    ///
    /// - `options`: the properties.
    /// - `page`: the character sets.
    /// - `line`: the connection to the machine.
    fn new(options: TerminalOptions, page: &'static CodePage, line: Box<dyn TerminalLine>) -> Self {
        Self { options, page, line, state: Mutex::default(), changed: Condvar::new() }
    }

    /// Returns the properties.
    pub fn options(&self) -> &TerminalOptions {
        &self.options
    }

    /// Locks the state.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the client that can use the terminal.
    fn client(&self) -> Result<Arc<Client>, LineLost> {
        let state = self.state();
        state.client.clone().filter(|_| state.is_ready).ok_or(LineLost)
    }

    /// Returns true if the terminal has a client.
    pub fn is_connected(&self) -> bool {
        self.client().is_ok()
    }

    /// Returns true if the terminal has a client, and this client has extended attributes.
    pub fn has_extended_attributes(&self) -> bool {
        self.client().is_ok_and(|client| client.has_extended_attributes)
    }

    /// Returns the address of the client.
    pub fn peer(&self) -> Option<IpAddr> {
        self.client().ok()?.stream.peer()
    }

    /// Tells the terminal that a channel program starts. The terminal then does not ask for
    /// attention.
    pub fn begin_use(&self) {
        self.state().is_in_use = true;
    }

    /// Tells the terminal that the channel program ended.
    pub fn end_use(&self) {
        self.state().is_in_use = false;
        self.changed.notify_all();
    }

    /// Removes the input for which the terminal asked for attention.
    pub fn discard_input(&self) {
        self.state().input = None;
    }

    /// Returns the input that the client sent, and removes it.
    pub fn take_input(&self) -> Option<Input> {
        let mut state = self.state();
        state.input.take().or_else(|| self.take_arrival(&mut state))
    }

    /// Returns the input that the client sent during the channel program.
    ///
    /// - `state`: the state.
    fn take_arrival(&self, state: &mut State) -> Option<Input> {
        let input = state.arrival.take();
        if input.is_some() {
            // The client can send the next input.
            self.changed.notify_all();
        }
        input
    }

    /// Waits for input of the client. The result is `None` after the time.
    ///
    /// - `limit`: the longest time to wait.
    pub fn wait_for_input(&self, limit: Duration) -> Result<Option<Input>, LineLost> {
        let state = self.state();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, limit, |state| {
                state.is_ready && state.input.is_none() && state.arrival.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !state.is_ready {
            return Err(LineLost);
        }
        Ok(state.input.take().or_else(|| self.take_arrival(&mut state)))
    }

    /// Sends bytes to the client. After an error, the connection ends.
    ///
    /// - `bytes`: the bytes, after the conversion for the Telnet protocol.
    fn send(&self, bytes: &[u8]) -> Result<(), LineLost> {
        let client = self.client()?;
        client.send(bytes).map_err(|_| {
            self.disconnect(&client);
            LineLost
        })
    }

    /// Sends a 3270 data stream to the client.
    ///
    /// - `data`: the command of the terminal and its data.
    pub fn send_record(&self, data: &[u8]) -> Result<(), LineLost> {
        self.send(&telnet::record(data))
    }

    /// Gives the terminal to a client. It returns false if the terminal already has one.
    ///
    /// - `client`: the client.
    fn reserve(&self, client: &Arc<Client>) -> bool {
        let mut state = self.state();
        if state.client.is_some() {
            return false;
        }
        *state = State { client: Some(Arc::clone(client)), ..State::default() };
        true
    }

    /// Lets the program use the client, and reports that the terminal is ready.
    ///
    /// - `client`: the client.
    fn connect(&self, client: &Arc<Client>) {
        let mut state = self.state();
        state.is_ready = state.has(client);
        drop(state);
        if self.options.kind != TerminalKind::Printer {
            // A program that already uses the terminal does not need the report.
            self.report_when_possible(client, |state| state.is_in_use, Signal::Ready);
        }
    }

    /// Ends the connection with a client.
    ///
    /// - `client`: the client. Nothing occurs if the terminal already has a different one.
    fn disconnect(&self, client: &Arc<Client>) {
        client.stream.close();
        let mut state = self.state();
        if state.has(client) {
            state.client = None;
            state.is_ready = false;
            state.arrival = None;
            self.changed.notify_all();
        }
    }

    /// Gives input to the program. The function waits until the program can accept it.
    ///
    /// - `client`: the client that sent the input.
    /// - `input`: the input.
    fn deliver(&self, client: &Arc<Client>, input: Input) {
        let signal = if input == Input::Break { Signal::Break } else { Signal::Attention };
        self.state().arrival = Some(input);
        self.changed.notify_all();
        self.report_when_possible(client, |state| state.arrival.is_none(), signal);
    }

    /// Reports a condition when no channel program uses the terminal. At the same time, the
    /// new input becomes available.
    ///
    /// - `client`: the client. If it goes away, the function ends without a report.
    /// - `is_obsolete`: returns true if the report is no longer necessary.
    /// - `signal`: the condition.
    fn report_when_possible(
        &self,
        client: &Arc<Client>,
        is_obsolete: impl Fn(&State) -> bool,
        signal: Signal,
    ) {
        let mut state = self.state();
        while state.has(client) && !is_obsolete(&state) {
            // The program must find the input when it gets the report. Thus the state stays
            // locked. A channel program that starts now waits for the lock in `begin_use`.
            let kind = self.options.kind;
            // The program reads each line of a typewriter. A new screen replaces the old one.
            let must_wait = state.is_in_use
                || kind == TerminalKind::Typewriter
                    && state.arrival.is_some()
                    && state.input.is_some();
            if !must_wait && (kind == TerminalKind::Printer || self.line.report(signal)) {
                if let Some(arrival) = state.arrival.take() {
                    // The report is the complete information about `Input::Break`.
                    state.input = Some(arrival).filter(|input| *input != Input::Break);
                }
                return;
            }
            state = self
                .changed
                .wait_timeout(state, RETRY_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl State {
    /// Returns true if a client uses the terminal.
    ///
    /// - `client`: the client.
    fn has(&self, client: &Arc<Client>) -> bool {
        self.client.as_ref().is_some_and(|current| Arc::ptr_eq(current, client))
    }
}

impl Drop for Terminal {
    /// Ends the connection.
    fn drop(&mut self) {
        if let Some(client) = self.state().client.take() {
            client.stream.close();
        }
    }
}

impl Typewriter for Terminal {
    fn is_ready(&self) -> bool {
        self.is_connected()
    }

    fn begin_use(&self) {
        Terminal::begin_use(self);
    }

    fn end_use(&self) {
        Terminal::end_use(self);
    }

    fn print(&self, text: &mut [u8], ends_line: bool) -> Result<(), LineLost> {
        self.page.decode(text);
        let mut bytes = telnet::text(text);
        if ends_line {
            bytes.extend(telnet::text(b"\n"));
        }
        self.send(&bytes)
    }

    fn ring(&self) -> Result<(), LineLost> {
        self.send(b"\x07")
    }

    fn ask(&self) -> Result<(), LineLost> {
        let state = self.state();
        let has_input = state.input.is_some() || state.arrival.is_some();
        drop(state);
        if has_input || !self.options.prompts {
            return Ok(());
        }
        let device = self.line.numbers().map_or(0, |numbers| numbers.device);
        self.send(&telnet::text(format!("{device:04X}: type a line\n").as_bytes()))
    }

    fn wait_for_input(&self, limit: Duration) -> Result<Option<Input>, LineLost> {
        Terminal::wait_for_input(self, limit)
    }
}
