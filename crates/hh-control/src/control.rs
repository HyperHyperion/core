// SPDX-License-Identifier: QPL-1.0

//! The address for the clients, and the data that all of them use.

use std::error::Error;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;
use std::{fmt, io, thread};

use hh_host::acceptor::{Acceptor, Stream};
use hh_system::Emulator;

use crate::EventLog;
use crate::client::Client;

/// The largest number of clients at the same time.
pub(crate) const MAX_CLIENTS: usize = 32;
/// The smallest number of characters in a token.
const SHORTEST_TOKEN: usize = 16;
/// The longest time for the last messages to the clients at the end.
const LAST_MESSAGES: Duration = Duration::from_secs(1);

/// The reason why the address did not open.
#[derive(Debug)]
pub enum OpenError {
    /// Each user of the host can connect to a TCP port. Thus it needs a token.
    NoToken,
    /// The host refused the address.
    Host(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoToken => write!(
                f,
                "a control interface with a TCP port needs a token with {SHORTEST_TOKEN} or more \
                 characters"
            ),
            Self::Host(error) => write!(f, "the control interface cannot start: {error}"),
        }
    }
}

impl Error for OpenError {}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        Self::Host(error)
    }
}

/// The data that all clients use.
pub(crate) struct Shared {
    pub emulator: Emulator,
    pub log: Arc<EventLog>,
    /// The text that a client must know.
    pub token: Option<String>,
    clients: AtomicUsize,
    /// The number of responses and event streams that are not complete.
    work: Mutex<usize>,
    work_ended: Condvar,
}

impl Shared {
    /// Tells that a message to a client is not complete. This is true until the result drops.
    pub fn begin_work(self: &Arc<Self>) -> Work {
        *self.work.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Work(Arc::clone(self))
    }
}

/// See [`Shared::begin_work`].
pub(crate) struct Work(Arc<Shared>);

impl Drop for Work {
    fn drop(&mut self) {
        *self.0.work.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.work_ended.notify_all();
    }
}

/// The control interface. It accepts clients until it drops.
pub struct Control {
    shared: Arc<Shared>,
    acceptor: Option<Acceptor>,
}

impl Control {
    /// Makes a control interface without an address.
    ///
    /// - `emulator`: the system that the clients control.
    /// - `log`: receives the events of this system.
    /// - `token`: the text that a client must know.
    fn new(emulator: Emulator, log: Arc<EventLog>, token: Option<String>) -> Self {
        let shared = Shared {
            emulator,
            log,
            token,
            clients: AtomicUsize::new(0),
            work: Mutex::new(0),
            work_ended: Condvar::new(),
        };
        Self { shared: Arc::new(shared), acceptor: None }
    }

    /// Opens an address for many clients.
    ///
    /// - `emulator`: the system that the clients control.
    /// - `log`: receives the events of this system.
    /// - `address`: the path of a Unix socket, which starts with `/`, or `host:port`, or a port
    ///   of this host.
    /// - `token`: the text that a client must know. It is necessary for a port.
    pub fn open(
        emulator: Emulator,
        log: Arc<EventLog>,
        address: &str,
        token: Option<String>,
    ) -> Result<Self, OpenError> {
        // Only the user of this process can use a Unix socket.
        let is_safe = address.starts_with('/');
        if !is_safe && token.as_ref().is_none_or(|token| token.len() < SHORTEST_TOKEN) {
            return Err(OpenError::NoToken);
        }
        let address = if is_safe || address.contains(':') {
            address.to_owned()
        } else {
            format!("127.0.0.1:{address}")
        };
        let mut control = Self::new(emulator, log, token);
        let shared = Arc::clone(&control.shared);
        control.acceptor = Some(Acceptor::bind(&address, move |stream| {
            if shared.clients.fetch_add(1, Ordering::AcqRel) < MAX_CLIENTS
                && start(&shared, Arc::clone(&stream), || {}).is_ok()
            {
                return;
            }
            shared.clients.fetch_sub(1, Ordering::AcqRel);
            stream.close();
        })?);
        Ok(control)
    }

    /// Serves one client that has a connection already.
    ///
    /// - `emulator`: the system that the client controls.
    /// - `log`: receives the events of this system.
    /// - `stream`: the connection.
    /// - `on_end`: a thread calls this function after the client closed the connection.
    pub fn connect(
        emulator: Emulator,
        log: Arc<EventLog>,
        stream: Arc<dyn Stream>,
        on_end: impl FnOnce() + Send + 'static,
    ) -> Result<Self, OpenError> {
        let control = Self::new(emulator, log, None);
        control.shared.clients.store(1, Ordering::Release);
        start(&control.shared, stream, on_end)?;
        Ok(control)
    }

    /// Returns the TCP port. It is useful if the address had port 0, for which the host selects
    /// a port.
    pub fn port(&self) -> Option<u16> {
        self.acceptor.as_ref()?.port()
    }
}

impl Drop for Control {
    /// Closes the address. If the system ended, the clients get their last messages.
    fn drop(&mut self) {
        self.acceptor = None;
        if self.shared.log.has_ended() {
            let work = self.shared.work.lock().unwrap_or_else(PoisonError::into_inner);
            let _ =
                self.shared.work_ended.wait_timeout_while(work, LAST_MESSAGES, |work| *work > 0);
        }
    }
}

/// Starts the thread for a client.
///
/// - `shared`: the data of all clients.
/// - `stream`: the connection.
/// - `on_end`: the thread calls this function at the end of the connection.
fn start(
    shared: &Arc<Shared>,
    stream: Arc<dyn Stream>,
    on_end: impl FnOnce() + Send + 'static,
) -> io::Result<()> {
    let shared = Arc::clone(shared);
    let thread = thread::Builder::new().name("control".to_owned());
    thread.spawn(move || {
        Client::new(Arc::clone(&shared), stream).serve();
        shared.clients.fetch_sub(1, Ordering::AcqRel);
        on_end();
    })?;
    Ok(())
}

/// Compares two tokens. The time does not show how many characters are the same.
///
/// - `correct`: the correct token.
/// - `token`: the token of the client.
pub(crate) fn is_same(correct: &str, token: &str) -> bool {
    let differences =
        correct.bytes().zip(token.bytes()).fold(0, |sum, (one, other)| sum | (one ^ other));
    correct.len() == token.len() && differences == 0
}
