// SPDX-License-Identifier: QPL-1.0
// SOCKET.C     (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from sockdev.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Socket servers that connect a device of the guest to another program.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// The longest time that [`SocketServer::read`] waits for data.
const READ_LIMIT: Duration = Duration::from_millis(100);
/// The time before the server calls the listener again.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);
/// The longest time to wait until the thread of the server closes the address.
const CLOSE_LIMIT: Duration = Duration::from_secs(1);

/// The direction of the data between the device and the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// The device reads the data of the client.
    FromClient,
    /// The device writes data to the client. The server ignores the data of the client.
    ToClient,
}

/// A connection with one client.
trait Stream: Send + Sync {
    /// Reads data. The result is zero after the client closed the connection.
    ///
    /// - `data`: the buffer.
    fn read(&self, data: &mut [u8]) -> io::Result<usize>;

    /// Writes all data.
    ///
    /// - `data`: the data.
    fn write_all(&self, data: &[u8]) -> io::Result<()>;

    /// Closes the connection. A thread that reads gets the end of the data.
    fn close(&self);
}

/// Makes a socket type of the standard library a [`Stream`].
macro_rules! stream {
    ($type:ty) => {
        impl Stream for $type {
            fn read(&self, data: &mut [u8]) -> io::Result<usize> {
                Read::read(&mut &*self, data)
            }

            fn write_all(&self, data: &[u8]) -> io::Result<()> {
                Write::write_all(&mut &*self, data)
            }

            fn close(&self) {
                // The client possibly closed the connection before.
                let _ = self.shutdown(Shutdown::Both);
            }
        }
    };
}

stream!(TcpStream);
#[cfg(unix)]
stream!(UnixStream);

/// The socket that waits for clients.
enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixListener, std::path::PathBuf),
}

impl Listener {
    /// Opens an address.
    ///
    /// - `address`: see [`SocketServer::bind`].
    fn bind(address: &str) -> io::Result<Self> {
        if address.starts_with('/') {
            return Self::bind_path(address);
        }
        let (host, port) = address.rsplit_once(':').unwrap_or(("0.0.0.0", address));
        let port = port.parse::<u16>().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("{port:?} is not a port number"))
        })?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        Ok(Self::Tcp(TcpListener::bind((host, port))?))
    }

    /// Opens a socket that has a path in the file system. It replaces an old socket, but not
    /// a different file.
    ///
    /// - `path`: the path.
    #[cfg(unix)]
    fn bind_path(path: &str) -> io::Result<Self> {
        use std::fs;
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};

        if fs::symlink_metadata(path).is_ok_and(|old| old.file_type().is_socket()) {
            fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(Self::Unix(listener, path.into()))
    }

    /// Tells that this host does not have sockets with a path.
    #[cfg(not(unix))]
    fn bind_path(_path: &str) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "this host has no sockets with a path"))
    }

    /// Waits for the next client.
    fn accept(&self) -> io::Result<Arc<dyn Stream>> {
        match self {
            Self::Tcp(listener) => {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(READ_LIMIT))?;
                Ok(Arc::new(stream))
            }
            #[cfg(unix)]
            Self::Unix(listener, _) => {
                let (stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(READ_LIMIT))?;
                Ok(Arc::new(stream))
            }
        }
    }

    /// Returns a function that connects to this socket. The connection ends a call of
    /// [`Listener::accept`] in a different thread.
    fn waker(&self) -> io::Result<Waker> {
        match self {
            Self::Tcp(listener) => {
                let mut address = listener.local_addr()?;
                if address.ip().is_unspecified() {
                    address.set_ip(match address {
                        SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                        SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
                    });
                }
                Ok(Box::new(move || drop(TcpStream::connect_timeout(&address, CLOSE_LIMIT))))
            }
            #[cfg(unix)]
            Self::Unix(_, path) => {
                let path = path.clone();
                Ok(Box::new(move || drop(UnixStream::connect(&path))))
            }
        }
    }

    /// Returns the port of a TCP socket.
    fn port(&self) -> Option<u16> {
        match self {
            Self::Tcp(listener) => listener.local_addr().ok().map(|address| address.port()),
            #[cfg(unix)]
            Self::Unix(..) => None,
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        if let Self::Unix(_, path) = self {
            // The user possibly removed the socket before.
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A function that ends the wait for a client.
type Waker = Box<dyn Fn() + Send + Sync>;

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

    /// Accepts the clients, one after the other, until the server closes.
    ///
    /// - `listener`: the socket.
    /// - `flow`: the direction of the data.
    /// - `on_connect`: see [`SocketServer::bind`].
    fn serve(&self, listener: &Listener, flow: Flow, on_connect: &dyn Fn() -> bool) {
        while !self.is_closed.load(Ordering::Acquire) {
            let Ok(stream) = listener.accept() else {
                // An example is a host that has no more file descriptors.
                thread::sleep(RETRY_INTERVAL);
                continue;
            };
            *self.client() = Some(Arc::clone(&stream));
            if self.is_closed.load(Ordering::Acquire) {
                break;
            }
            while self.has(&stream) && !on_connect() {
                thread::sleep(RETRY_INTERVAL);
            }
            match flow {
                Flow::FromClient => self.wait_until_free(),
                Flow::ToClient => self.discard_input(&stream),
            }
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

/// Returns true if an error only tells that there are no data yet.
///
/// - `error`: the error.
fn is_temporary(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// A server that connects one client at a time to a device. Other clients wait until the first
/// one goes away.
pub struct SocketServer {
    shared: Arc<Shared>,
    waker: Waker,
    port: Option<u16>,
    /// The thread drops the other end after it closed the address.
    has_ended: Mutex<Receiver<()>>,
}

impl SocketServer {
    /// Opens an address and waits for clients in a different thread.
    ///
    /// - `address`: `port`, `host:port`, or the path of a Unix socket, which starts with `/`.
    /// - `flow`: the direction of the data.
    /// - `on_connect`: the server calls this function when a client connects. If the result is
    ///   false, the server calls it again after some time.
    pub fn bind(
        address: &str,
        flow: Flow,
        on_connect: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let listener = Listener::bind(address)?;
        let (waker, port) = (listener.waker()?, listener.port());
        let shared = Arc::new(Shared::default());
        let (sender, has_ended) = mpsc::channel::<()>();
        let server = Arc::clone(&shared);
        thread::Builder::new().name(format!("socket {address}")).spawn(move || {
            server.serve(&listener, flow, &on_connect);
            drop(listener);
            drop(sender);
        })?;
        Ok(Self { shared, waker, port, has_ended: Mutex::new(has_ended) })
    }

    /// Returns the TCP port. It is useful if the address had port 0, for which the host selects
    /// a port.
    pub fn port(&self) -> Option<u16> {
        self.port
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
    /// Closes the connection and the address.
    fn drop(&mut self) {
        self.shared.is_closed.store(true, Ordering::Release);
        self.disconnect();
        (self.waker)();
        // The next owner of the address needs it immediately. But the thread can wait for a
        // lock that the caller has. Thus this function does not wait without a limit.
        let has_ended = self.has_ended.get_mut().unwrap_or_else(PoisonError::into_inner);
        let _ = has_ended.recv_timeout(CLOSE_LIMIT);
    }
}
