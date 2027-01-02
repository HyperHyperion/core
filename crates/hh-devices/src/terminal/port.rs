// SPDX-License-Identifier: QPL-1.0

//! An address of the host that belongs to one device.
//!
//! The device uses the clients of this address itself. They do not get a terminal of the
//! configuration. An example is a communications controller, which has its own terminals.

use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use hh_host::acceptor::{Acceptor, Stream};
use hh_text::CodePage;

use super::server::{Directory, lock};
use super::session::{Session, assembler};
use super::{Client, TerminalKind, telnet};
use crate::typewriter::{Input, LineLost};

/// The longest line that a client can send. The port ignores the other characters.
const LONGEST_LINE: usize = 1000;

/// A device that uses the clients of a port. Only one client at a time uses the port. The thread
/// of the client calls the functions.
pub trait PortUser: Send + Sync {
    /// Uses a new client.
    ///
    /// - `caller`: the client.
    fn connect(&self, caller: Caller);

    /// Gets input of the client.
    ///
    /// - `input`: the input. The text of a typewriter is in the character set of the guest.
    fn receive(&self, input: Input);

    /// Ends the use of the client, because the connection ended.
    fn disconnect(&self);
}

/// The client that uses a port.
#[derive(Clone)]
pub struct Caller {
    client: Arc<Client>,
    kind: TerminalKind,
    page: &'static CodePage,
}

impl Caller {
    /// Returns the type of the terminal.
    pub fn kind(&self) -> TerminalKind {
        self.kind
    }

    /// Returns the address of the client.
    pub fn peer(&self) -> Option<IpAddr> {
        self.client.stream.peer()
    }

    /// Sends data.
    ///
    /// - `data`: the data, in the format of the guest.
    /// - `is_last`: these are the last data of a 3270 data stream.
    pub fn send(&self, data: &[u8], is_last: bool) -> Result<(), LineLost> {
        let bytes = match (self.kind, is_last) {
            (TerminalKind::Typewriter, _) => {
                let mut text = data.to_vec();
                self.page.decode(&mut text);
                // The protocol adds the carriage return before each new line.
                let mut lines = Vec::with_capacity(text.len());
                for byte in text {
                    if byte == b'\n' && lines.last() == Some(&b'\r') {
                        lines.pop();
                    }
                    lines.push(byte);
                }
                telnet::text(&lines)
            }
            (_, true) => telnet::record(data),
            (_, false) => telnet::binary(data),
        };
        self.client.send(&bytes).map_err(|_| LineLost)
    }

    /// Shows a line on a typewriter.
    ///
    /// - `text`: the line, in the character set of the host.
    pub fn note(&self, text: &str) -> Result<(), LineLost> {
        self.client.send(&telnet::text(format!("{text}\n").as_bytes())).map_err(|_| LineLost)
    }

    /// Ends the connection.
    pub fn close(&self) {
        self.client.stream.close();
    }
}

/// The client that is connected, and the state of the port.
#[derive(Default)]
struct Current {
    stream: Option<Arc<dyn Stream>>,
    is_closed: bool,
}

/// An open address of a device. The address closes when the value drops.
pub struct Port {
    current: Arc<Mutex<Current>>,
    acceptor: Acceptor,
}

impl Port {
    /// Opens an address. The next client waits until the first one goes away.
    ///
    /// - `address`: see [`Acceptor::bind`].
    /// - `directory`: the data of the terminal server.
    /// - `note`: the line that the client sees first.
    /// - `user`: the device.
    pub(super) fn open(
        address: &str,
        directory: Arc<Directory>,
        note: String,
        user: Arc<dyn PortUser>,
    ) -> io::Result<Self> {
        let current = Arc::<Mutex<Current>>::default();
        let state = Arc::clone(&current);
        let acceptor = Acceptor::bind(address, move |stream| {
            let mut current = lock(&state);
            if !current.is_closed {
                current.stream = Some(Arc::clone(&stream));
                drop(current);
                serve(&directory, &note, user.as_ref(), Arc::clone(&stream));
                lock(&state).stream = None;
            }
            stream.close();
        })?;
        Ok(Self { current, acceptor })
    }

    /// Returns the TCP port.
    pub fn number(&self) -> Option<u16> {
        self.acceptor.port()
    }
}

impl Drop for Port {
    /// Ends the connection with the client. The thread can then close the address.
    fn drop(&mut self) {
        let mut current = lock(&self.current);
        current.is_closed = true;
        if let Some(stream) = current.stream.take() {
            stream.close();
        }
    }
}

/// Connects a client to the device until the connection ends.
///
/// - `directory`: the data of the terminal server.
/// - `note`: the line that the client sees first.
/// - `user`: the device.
/// - `stream`: the connection.
fn serve(directory: &Directory, note: &str, user: &dyn PortUser, stream: Arc<dyn Stream>) {
    let mut session = Session::new(stream);
    let Ok(wish) = session.negotiate() else { return };
    let (kind, page) = (wish.kind, directory.page);
    let client = session.client(&wish);
    if client.send(&directory.note(kind, note)).is_ok() {
        user.connect(Caller { client: Arc::clone(&client), kind, page });
        session.serve(&client, assembler(kind, page, LONGEST_LINE), |input| user.receive(input));
        user.disconnect();
    }
}
