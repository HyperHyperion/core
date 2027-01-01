// SPDX-License-Identifier: QPL-1.0
// SOCKET.C     (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from sockdev.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Socket servers that connect a device of the guest to another program.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use crate::acceptor::{Acceptor, Stream, is_temporary};

/// The time before the server tells the device about a client again.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// The direction of the data between the device and the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// The device reads the data of the client.
    FromClient,
    /// The device writes data to the client. The server ignores the data of the client.
    ToClient,
}

/// The state that the device and the thread of the server use.
#[derive(Default)]
struct Shared {
    client: Mutex<Option<Arc<dyn Stream>>>,
    /// A notification tells that the client went away.
    is_free: Condvar,
    is_closed: AtomicBool,
}

impl Shared {
    /// Locks the connection.
    fn client(&self) -> MutexGuard<'_, Option<Arc<dyn Stream>>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the connection.
    ///
    /// - `stream`: the connection. Nothing occurs if the server already has a different one.
    fn disconnect(&self, stream: &Arc<dyn Stream>) {
        stream.close();
        self.client().take_if(|client| Arc::ptr_eq(client, stream));
        self.is_free.notify_all();
    }

    /// Connects one client to the device until the connection ends.
    ///
    /// - `stream`: the connection.
    /// - `flow`: the direction of the data.
    /// - `on_connect`: see [`SocketServer::bind`].
    fn serve(&self, stream: &Arc<dyn Stream>, flow: Flow, on_connect: &dyn Fn() -> bool) {
        *self.client() = Some(Arc::clone(stream));
        if self.is_closed.load(Ordering::Acquire) {
            return;
        }
        while self.has(stream) && !on_connect() {
            thread::sleep(RETRY_INTERVAL);
        }
        match flow {
            Flow::FromClient => self.wait_until_free(),
            Flow::ToClient => self.discard_input(stream),
        }
    }

    /// Returns true if a connection is the current one.
    ///
    /// - `stream`: the connection.
    fn has(&self, stream: &Arc<dyn Stream>) -> bool {
        self.client().as_ref().is_some_and(|client| Arc::ptr_eq(client, stream))
    }

    /// Waits until the device ends the connection.
    fn wait_until_free(&self) {
        let client = self.client();
        drop(
            self.is_free
                .wait_while(client, |client| client.is_some())
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// Reads and ignores data until the client closes the connection. Thus the device knows
    /// that the client went away before it writes the next data.
    ///
    /// - `stream`: the connection.
    fn discard_input(&self, stream: &Arc<dyn Stream>) {
        let mut ignored = [0; 256];
        loop {
            match stream.read(&mut ignored) {
                Ok(0) => break,
                Err(error) if !is_temporary(&error) => break,
                _ => {}
            }
        }
        self.disconnect(stream);
    }
}

/// A server that connects one client at a time to a device. Other clients wait until the first
/// one goes away.
pub struct SocketServer {
    shared: Arc<Shared>,
    acceptor: Acceptor,
}

impl SocketServer {
    /// Opens an address and waits for clients in a different thread.
    ///
    /// - `address`: see [`Acceptor::bind`].
    /// - `flow`: the direction of the data.
    /// - `on_connect`: the server calls this function when a client connects. If the result is
    ///   false, the server calls it again after some time.
    pub fn bind(
        address: &str,
        flow: Flow,
        on_connect: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let server = Arc::clone(&shared);
        let acceptor = Acceptor::bind(address, move |stream| {
            server.serve(&stream, flow, &on_connect);
        })?;
        Ok(Self { shared, acceptor })
    }

    /// Returns the TCP port. It is useful if the address had port 0, for which the host selects
    /// a port.
    pub fn port(&self) -> Option<u16> {
        self.acceptor.port()
    }

    /// Returns true if there is a client.
    pub fn is_connected(&self) -> bool {
        self.shared.client().is_some()
    }

    /// Returns the connection.
    fn client(&self) -> io::Result<Arc<dyn Stream>> {
        self.shared.client().clone().ok_or_else(|| io::ErrorKind::NotConnected.into())
    }

    /// Ends the connection with the client.
    pub fn disconnect(&self) {
        if let Ok(stream) = self.client() {
            self.shared.disconnect(&stream);
        }
    }

    /// Reads data of the client. The result is zero if the client closed the connection. If
    /// there are no data for a short time, the error is [`io::ErrorKind::WouldBlock`].
    ///
    /// - `data`: the buffer.
    pub fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        let stream = self.client()?;
        match stream.read(data) {
            Err(error) if is_temporary(&error) => Err(io::ErrorKind::WouldBlock.into()),
            Ok(count) if count > 0 => Ok(count),
            result => {
                self.shared.disconnect(&stream);
                result
            }
        }
    }

    /// Writes data to the client. After an error, the connection ends.
    ///
    /// - `data`: the data.
    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        let stream = self.client()?;
        stream.write_all(data).inspect_err(|_| self.shared.disconnect(&stream))
    }
}

impl Drop for SocketServer {
    /// Ends the connection. After this, the acceptor closes the address.
    fn drop(&mut self) {
        self.shared.is_closed.store(true, Ordering::Release);
        self.disconnect();
    }
}
