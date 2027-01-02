// SPDX-License-Identifier: QPL-1.0
// COMMADPT.C   (C) Copyright Roger Bowler & Others, 2002-2012
//              (C) Copyright, MHP, 2007-2008 (see below)
//              TTY Mode Additions (C) Copyright, 2007 MHP <ikj1234i at yahoo dot com>
//              2741 Mode Additions (C) Copyright, 2008 MHP <ikj1234i at yahoo dot com>
// Translated to Rust from commadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A communication line with one terminal, or with one different computer, at the other end.
//!
//! A [`Line`] is a connection through a network of the host. Its operations are the functions of
//! the adapter 2703. A `Discipline` contains the protocol, without a connection to the host.

mod bisync;
mod code;
mod start_stop;

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use std::{fmt, io};

use hh_host::acceptor::{self, Acceptor, Stream, is_temporary};
use hh_text::CodePage;

use bisync::Bisync;
use start_stop::StartStop;
pub use start_stop::{Code, Options as StartStopOptions, Terminal};

/// Shows a message to the operator.
pub type Notice = Box<dyn Fn(String) + Send + Sync>;

/// The end of an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The operation was successful.
    Complete,
    /// The line got the end of the transmission, the program ended the operation, or the program
    /// must read before it writes.
    Exception,
    /// A station answered when the program polled it. The program must skip one command.
    Skip,
    /// The other end is not connected, or the operator interrupted the program.
    Intervention,
    /// The line cannot answer a call.
    CannotAnswer,
    /// The other end of a leased line does not answer.
    NoAnswer,
    /// The other end sent no data.
    TimeOut,
    /// The list of the stations to poll is not correct.
    BadList,
    /// The state of the line does not permit the command.
    Rejected,
    /// The line cannot make a call.
    CannotCall,
    /// The line must be disabled before a call.
    IsEnabled,
    /// The line is not enabled.
    NotEnabled,
}

/// The data of a command that reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The data.
    pub data: Vec<u8>,
    /// The end of the operation.
    pub ending: Ending,
}

impl From<Ending> for Reply {
    fn from(ending: Ending) -> Self {
        Self { data: Vec::new(), ending }
    }
}

/// The next step when the program polls stations.
enum Poll {
    /// Send these bytes, and wait for the answer of the station.
    Ask(Vec<u8>),
    /// The operation ends.
    End(Ending),
}

/// The protocol of a line. If a function returns `None`, the operation must wait for more bytes.
trait Discipline: Send {
    /// Prepares a new connection. The result is for the other end.
    fn connect(&mut self) -> Vec<u8>;

    /// Removes all data.
    fn clear(&mut self);

    /// Takes bytes of the other end. The result is an answer.
    ///
    /// - `bytes`: the bytes.
    fn receive(&mut self, bytes: &[u8]) -> Vec<u8>;

    /// Returns true if the other end must wait until the program reads.
    fn is_full(&self) -> bool;

    /// Returns true if the program must write, because its data are not complete.
    fn must_write(&self) -> bool {
        false
    }

    /// Changes the mode of the line.
    ///
    /// - `mode`: the byte of the program.
    fn set_mode(&mut self, mode: u8) {
        let _ = mode;
    }

    /// Ends the operation that waits for input, if there is input.
    fn prepare(&mut self) -> Option<Ending>;

    /// Returns the next data for the program.
    fn read(&mut self) -> Option<Reply>;

    /// Gets the data back that the command had no storage for. The next command reads them.
    ///
    /// - `rest`: the data.
    fn keep(&mut self, rest: &[u8]);

    /// Makes the bytes for the other end from the data of the program.
    ///
    /// - `data`: the data.
    fn write(&mut self, data: &[u8]) -> Result<Vec<u8>, Ending>;

    /// Starts to poll the next station.
    ///
    /// - `next`: returns the next byte of the list of the program.
    fn poll(&mut self, next: &mut dyn FnMut() -> Option<u8>) -> Poll {
        let _ = next;
        Poll::End(Ending::Rejected)
    }

    /// Returns the answer of a station. `Complete` tells that it has no data.
    fn answer(&mut self) -> Option<Ending> {
        None
    }
}

/// The protocols.
#[derive(Clone, Debug)]
pub enum Protocol {
    /// Binary Synchronous Communications.
    Bisync,
    /// The protocol of typewriter terminals.
    StartStop(StartStopOptions),
}

/// The properties of a line.
pub struct Options {
    /// The protocol.
    pub protocol: Protocol,
    /// The address at which the line answers calls. See [`Acceptor::bind`].
    pub address: Option<String>,
    /// The other end of a leased line. The line connects to it without a number.
    pub remote: Option<SocketAddrV4>,
    /// The program can make calls with a number.
    pub can_call: bool,
    /// The longest time in which a command that reads waits for data.
    pub read_limit: Option<Duration>,
    /// The longest time in which the program waits for the answer of a station.
    pub poll_limit: Option<Duration>,
    /// The line that a typewriter terminal gets first.
    pub greeting: String,
}

/// The state of a line that can change.
struct State {
    discipline: Box<dyn Discipline>,
    connection: Option<Arc<dyn Stream>>,
    /// The number of the connection. The thread of an old connection sees that it must end.
    number: u64,
    is_enabled: bool,
    /// The program waits for a call.
    wants_call: bool,
    /// The number of the call that the line makes. It is `None` after the call ended.
    calling: Option<u64>,
    /// The number of calls that the line made.
    calls: u64,
    /// The last call through the leased line had no answer. The line then waits for a call of the
    /// other end, and does not immediately repeat its own call.
    has_no_answer: bool,
    /// A connection started after the program enabled the line. The other end can close it before
    /// the operation of the program continues. The call was then also successful.
    was_connected: bool,
    /// The time of the last input.
    last_input: Instant,
}

/// The data that the threads of a line share.
struct Shared {
    options: Options,
    state: Mutex<State>,
    changed: Condvar,
    tell: Notice,
}

impl Shared {
    /// Returns the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Uses a new connection.
    ///
    /// - `state`: the state.
    /// - `stream`: the connection.
    fn attach(self: &Arc<Self>, state: &mut State, stream: Arc<dyn Stream>) -> io::Result<()> {
        // The connection also operates without these properties.
        let _ = stream.make_interactive();
        let mut greeting = state.discipline.connect();
        if let Protocol::StartStop(_) = self.options.protocol {
            greeting.extend(format!("{}\r\n", self.options.greeting).as_bytes());
        }
        stream.write_all(&greeting)?;
        state.number += 1;
        let (shared, reader, number) = (Arc::clone(self), Arc::clone(&stream), state.number);
        thread::Builder::new()
            .name("line".to_owned())
            .spawn(move || shared.serve(&*reader, number))?;
        state.connection = Some(stream);
        (state.wants_call, state.calling, state.has_no_answer) = (false, None, false);
        state.was_connected = true;
        self.changed.notify_all();
        Ok(())
    }

    /// Accepts or rejects a call from the other end.
    ///
    /// - `stream`: the connection.
    fn answer(self: &Arc<Self>, stream: Arc<dyn Stream>) {
        let mut state = self.lock();
        let is_possible = state.wants_call || self.options.remote.is_some();
        if state.connection.is_some()
            || !is_possible
            || self.attach(&mut state, Arc::clone(&stream)).is_err()
        {
            stream.close();
        }
    }

    /// Makes a call in a different thread. Thus the program can end the operation.
    ///
    /// - `state`: the state.
    /// - `remote`: the address of the other end.
    fn call(self: &Arc<Self>, state: &mut State, remote: SocketAddrV4) {
        state.calls += 1;
        let (shared, number) = (Arc::clone(self), state.calls);
        let thread = thread::Builder::new().name("call".to_owned()).spawn(move || {
            let result = acceptor::call(remote);
            let mut state = shared.lock();
            if state.calling != Some(number) {
                // The program does not wait for the call, or the other end was faster.
                if let Ok(stream) = result {
                    stream.close();
                }
                return;
            }
            if let Err(error) = result.and_then(|stream| shared.attach(&mut state, stream)) {
                // The operator gets the message before the program gets the status.
                drop(state);
                (shared.tell)(format!("the call to {remote} was not successful: {error}"));
                let mut state = shared.lock();
                // The program possibly made a different call during the message.
                if state.calling == Some(number) {
                    state.calling = None;
                    shared.changed.notify_all();
                }
            }
        });
        state.calling = thread.is_ok().then_some(number);
    }

    /// Reads the bytes of the other end until the connection ends.
    ///
    /// - `stream`: the connection.
    /// - `number`: its number.
    fn serve(&self, stream: &dyn Stream, number: u64) {
        let mut bytes = [0; 0x1000];
        loop {
            let state = self
                .changed
                .wait_while(self.lock(), |state| {
                    state.number == number && state.discipline.is_full()
                })
                .unwrap_or_else(PoisonError::into_inner);
            drop(state);
            let result = stream.read(&mut bytes);
            let mut state = self.lock();
            if state.number != number {
                return;
            }
            let count = match result {
                Err(error) if is_temporary(&error) => continue,
                Ok(count) => count,
                Err(_) => 0,
            };
            if count == 0 {
                state.disconnect();
                self.changed.notify_all();
                return;
            }
            state.last_input = Instant::now();
            let answer = state.discipline.receive(&bytes[..count]);
            self.changed.notify_all();
            drop(state);
            // After an error, the next function that reads finds the end of the connection.
            let _ = stream.write_all(&answer);
        }
    }
}

impl State {
    /// Ends the connection. The program can read the data that arrived before.
    fn disconnect(&mut self) {
        self.number += 1;
        if let Some(stream) = self.connection.take() {
            stream.close();
        }
    }
}

/// A communication line. Each function that waits has the argument `is_halted`, which returns
/// true if the program ends the operation. Call the function of [`Line::waker`] when the value
/// changes.
pub struct Line {
    shared: Arc<Shared>,
    acceptor: Option<Acceptor>,
}

impl Line {
    /// Opens a line. The line is not enabled.
    ///
    /// - `options`: the properties.
    /// - `page`: the character sets.
    /// - `tell`: shows a message to the operator.
    pub fn open(options: Options, page: &CodePage, tell: Notice) -> io::Result<Self> {
        let discipline: Box<dyn Discipline> = match &options.protocol {
            Protocol::Bisync => Box::new(Bisync::default()),
            Protocol::StartStop(options) => Box::new(StartStop::new(options.clone(), page)),
        };
        let state = State {
            discipline,
            connection: None,
            number: 0,
            is_enabled: false,
            wants_call: false,
            calling: None,
            calls: 0,
            has_no_answer: false,
            was_connected: false,
            last_input: Instant::now(),
        };
        let address = options.address.clone();
        let (state, changed) = (Mutex::new(state), Condvar::new());
        let shared = Arc::new(Shared { options, state, changed, tell });
        let user = Arc::clone(&shared);
        let acceptor = address
            .map(|address| Acceptor::bind(&address, move |stream| user.answer(stream)))
            .transpose()?;
        Ok(Self { shared, acceptor })
    }

    /// Returns the TCP port at which the line answers calls.
    pub fn port(&self) -> Option<u16> {
        self.acceptor.as_ref().and_then(Acceptor::port)
    }

    /// Makes a function that wakes the operations. They then examine if they must end.
    pub fn waker(&self) -> impl Fn() + Send + Sync + use<> {
        let shared = Arc::downgrade(&self.shared);
        move || {
            if let Some(shared) = shared.upgrade() {
                // No operation can be between its test and its wait while this function has the
                // lock.
                drop(shared.lock());
                shared.changed.notify_all();
            }
        }
    }

    /// Waits for an event.
    ///
    /// - `is_halted`: see [`Line`].
    /// - `limit`: the longest time without input.
    /// - `event`: returns the result of the operation after the event.
    fn wait<T>(
        &self,
        is_halted: &dyn Fn() -> bool,
        limit: Option<Duration>,
        mut event: impl FnMut(&mut State) -> Option<T>,
    ) -> Result<T, Ending> {
        let start = Instant::now();
        let mut state = self.shared.lock();
        loop {
            if is_halted() {
                return Err(Ending::Exception);
            }
            if let Some(result) = event(&mut state) {
                // The other end possibly waits until the program read its data.
                self.shared.changed.notify_all();
                return Ok(result);
            }
            let Some(limit) = limit else {
                state = self.shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let end = state.last_input.max(start) + limit;
            let Some(rest) = end.checked_duration_since(Instant::now()) else {
                return Err(Ending::TimeOut);
            };
            let result = self.shared.changed.wait_timeout(state, rest);
            state = result.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Waits until the line is connected, or until its call ends without an answer.
    ///
    /// - `is_halted`: see [`Line`].
    /// - `failure`: the result if there is no answer.
    fn wait_for_connection(&self, is_halted: &dyn Fn() -> bool, failure: Ending) -> Ending {
        let result = self.wait(is_halted, None, |state| {
            if state.connection.is_some() || state.was_connected {
                state.is_enabled = true;
                Some(Ending::Complete)
            } else {
                // A line that only waits for the other end has no call that can fail.
                let can_wait = state.wants_call || state.has_no_answer || state.calling.is_some();
                (!can_wait).then_some(failure)
            }
        });
        let mut state = self.shared.lock();
        (state.wants_call, state.calling) = (false, None);
        state.has_no_answer = result == Ok(Ending::NoAnswer);
        result.unwrap_or_else(|ending| ending)
    }

    /// Enables the line. The operation waits until the other end is connected.
    ///
    /// - `is_halted`: see [`Line`].
    pub fn enable(&self, is_halted: &dyn Fn() -> bool) -> Ending {
        let options = &self.shared.options;
        let mut state = self.shared.lock();
        state.was_connected = false;
        match options.remote {
            None if options.address.is_none() => return Ending::CannotAnswer,
            None => state.wants_call = state.connection.is_none(),
            Some(remote) if state.connection.is_none() && !state.has_no_answer => {
                self.shared.call(&mut state, remote);
            }
            Some(_) => {}
        }
        drop(state);
        self.wait_for_connection(is_halted, Ending::NoAnswer)
    }

    /// Calls the other end, and enables the line.
    ///
    /// - `number`: the number that the program dials: an address and a port. The last four bits of each
    ///   byte are a digit, `D` between two parts, or `C` at the end.
    /// - `is_halted`: see [`Line`].
    pub fn dial(&self, number: &[u8], is_halted: &dyn Fn() -> bool) -> Ending {
        if !self.shared.options.can_call {
            return Ending::CannotCall;
        }
        let mut state = self.shared.lock();
        if state.is_enabled {
            return Ending::IsEnabled;
        }
        let Some(remote) = read_number(number) else { return Ending::Intervention };
        state.was_connected = false;
        self.shared.call(&mut state, remote);
        drop(state);
        self.wait_for_connection(is_halted, Ending::Intervention)
    }

    /// Disables the line, and removes all data. If the line is not leased, the connection ends.
    pub fn disable(&self) {
        let mut state = self.shared.lock();
        state.discipline.clear();
        state.is_enabled = false;
        if self.shared.options.remote.is_none() {
            state.disconnect();
        }
        self.shared.changed.notify_all();
    }

    /// Changes the mode of the line.
    ///
    /// - `mode`: returns the byte of the program.
    pub fn set_mode(&self, mode: impl FnOnce() -> u8) -> Ending {
        let mut state = self.shared.lock();
        if state.discipline.must_write() {
            return Ending::Rejected;
        }
        state.discipline.set_mode(mode());
        Ending::Complete
    }

    /// Examines if a command that waits for data can start.
    fn examine(&self) -> Result<(), Ending> {
        let state = self.shared.lock();
        if !state.is_enabled {
            Err(Ending::NotEnabled)
        } else if state.discipline.must_write() {
            Err(Ending::Rejected)
        } else {
            Ok(())
        }
    }

    /// Waits until there is input, and does not read it.
    ///
    /// - `is_halted`: see [`Line`].
    pub fn prepare(&self, is_halted: &dyn Fn() -> bool) -> Ending {
        let wait = || {
            self.wait(is_halted, None, |state| {
                let lost = state.connection.is_none().then_some(Ending::Intervention);
                state.discipline.prepare().or(lost)
            })
        };
        self.examine().and_then(|()| wait()).unwrap_or_else(|ending| ending)
    }

    /// Reads data.
    ///
    /// - `has_limit`: the wait for data has a time limit.
    /// - `is_halted`: see [`Line`].
    pub fn read(&self, has_limit: bool, is_halted: &dyn Fn() -> bool) -> Reply {
        let limit = self.shared.options.read_limit.filter(|_| has_limit);
        let wait = || {
            self.wait(is_halted, limit, |state| {
                let lost = state.connection.is_none().then(|| Ending::Intervention.into());
                state.discipline.read().or(lost)
            })
        };
        self.examine().and_then(|()| wait()).unwrap_or_else(Reply::from)
    }

    /// Returns the data that the command had no storage for. The next command reads them.
    ///
    /// - `rest`: the data.
    pub fn keep(&self, rest: &[u8]) {
        self.shared.lock().discipline.keep(rest);
    }

    /// Writes data.
    ///
    /// - `data`: the data.
    pub fn write(&self, data: &[u8]) -> Ending {
        let mut state = self.shared.lock();
        let Some(stream) = state.connection.clone() else { return Ending::Intervention };
        if !state.is_enabled {
            return Ending::Rejected;
        }
        match state.discipline.write(data) {
            Err(ending) => ending,
            Ok(bytes) => {
                drop(state);
                self.send(&*stream, &bytes)
            }
        }
    }

    /// Sends bytes to the other end.
    ///
    /// - `stream`: the connection.
    /// - `bytes`: the bytes.
    fn send(&self, stream: &dyn Stream, bytes: &[u8]) -> Ending {
        match stream.write_all(bytes) {
            Ok(()) => Ending::Complete,
            Err(_) => Ending::Intervention,
        }
    }

    /// Polls stations until one of them has data.
    ///
    /// - `next`: returns the next byte of the list of the program.
    /// - `is_halted`: see [`Line`].
    pub fn poll(
        &self,
        next: &mut dyn FnMut() -> Option<u8>,
        is_halted: &dyn Fn() -> bool,
    ) -> Ending {
        if let Err(ending) = self.examine() {
            return ending;
        }
        loop {
            let mut state = self.shared.lock();
            let Some(stream) = state.connection.clone() else { return Ending::Intervention };
            let bytes = match state.discipline.poll(next) {
                Poll::End(ending) => return ending,
                Poll::Ask(bytes) => bytes,
            };
            drop(state);
            let sent = self.send(&*stream, &bytes);
            if sent != Ending::Complete {
                return sent;
            }
            let answer = self.wait(is_halted, self.shared.options.poll_limit, |state| {
                let lost = state.connection.is_none().then_some(Ending::Intervention);
                state.discipline.answer().or(lost)
            });
            match answer {
                Ok(Ending::Complete) => {}
                Ok(ending) | Err(ending) => return ending,
            }
        }
    }
}

impl Drop for Line {
    /// Ends the connection and its thread.
    fn drop(&mut self) {
        self.acceptor = None;
        self.shared.lock().disconnect();
        self.shared.changed.notify_all();
    }
}

impl fmt::Display for Line {
    /// Writes the protocol and the state.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.shared.options.protocol {
            Protocol::Bisync => "BSC",
            Protocol::StartStop(_) => "start-stop",
        })?;
        if let Some(port) = self.port() {
            write!(f, " port {port}")?;
        }
        let state = self.shared.lock();
        f.write_str(if state.is_enabled { " enabled" } else { " disabled" })?;
        match state.connection.as_ref().map(|stream| stream.peer()) {
            Some(Some(peer)) => write!(f, " connected to {peer}"),
            Some(None) => f.write_str(" connected"),
            None if state.wants_call => f.write_str(", waits for a call"),
            None => Ok(()),
        }
    }
}

/// Reads the number that a program dials. It contains the four parts of an address and a port.
/// The result is `None` if the number is not correct.
///
/// - `number`: see [`Line::dial`].
fn read_number(number: &[u8]) -> Option<SocketAddrV4> {
    /// Ends the number.
    const END: u8 = 0x0C;
    /// Divides two parts of the number.
    const SEPARATOR: u8 = 0x0D;
    let digits = match number.split_last() {
        Some((last, digits)) if last & 0x0F == END => digits,
        _ => number,
    };
    let mut parts = [0u32; 5];
    let mut position = 0;
    for byte in digits {
        match byte & 0x0F {
            digit @ 0..=9 => {
                let part = &mut parts[position];
                *part = *part * 10 + u32::from(digit);
                if *part > u16::MAX.into() {
                    return None;
                }
            }
            SEPARATOR if position < 4 => position += 1,
            _ => return None,
        }
    }
    let [a, b, c, d, port] = parts;
    let byte = |part| u8::try_from(part).ok();
    let address = Ipv4Addr::new(byte(a)?, byte(b)?, byte(c)?, byte(d)?);
    (position == 4).then(|| SocketAddrV4::new(address, port as u16))
}

#[cfg(test)]
mod tests;
