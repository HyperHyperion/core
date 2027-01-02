// SPDX-License-Identifier: QPL-1.0
// SOCKET.C     (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from sockdev.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Addresses of the host to which other programs can connect.

use std::io::{self, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream,
};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};

/// The longest time that [`Stream::read`] waits for data.
pub(crate) const READ_LIMIT: Duration = Duration::from_millis(100);
/// The longest time to wait for the answer to [`call`].
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// The time before the thread calls the listener again after an error.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);
/// The longest time to wait until the thread closes the address.
const CLOSE_LIMIT: Duration = Duration::from_secs(1);
/// The time without data after which the host examines if the client is still there.
const KEEPALIVE_TIME: Duration = Duration::from_secs(3);
/// The time between two examinations that have no answer.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);

/// A connection with one client.
pub trait Stream: Send + Sync {
    /// Reads data. The result is zero after the client closed the connection. If there are no
    /// data for a short time, the error is temporary: see [`is_temporary`].
    ///
    /// - `data`: the buffer.
    fn read(&self, data: &mut [u8]) -> io::Result<usize>;

    /// Writes all data.
    ///
    /// - `data`: the data.
    fn write_all(&self, data: &[u8]) -> io::Result<()>;

    /// Closes the connection. A thread that reads gets the end of the data.
    fn close(&self);

    /// Returns the address of the client. It is `None` for a socket with a path.
    fn peer(&self) -> Option<IpAddr>;

    /// Prepares the connection for a person who works at a terminal. The host sends small data
    /// immediately, and it finds clients that went away without an end of the connection.
    fn make_interactive(&self) -> io::Result<()>;
}

/// Makes the functions of [`Stream`] that are the same for all socket types.
macro_rules! common_functions {
    () => {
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
    };
}

impl Stream for TcpStream {
    common_functions!();

    fn peer(&self) -> Option<IpAddr> {
        self.peer_addr().ok().map(|address| address.ip().to_canonical())
    }

    fn make_interactive(&self) -> io::Result<()> {
        self.set_nodelay(true)?;
        let keepalive =
            TcpKeepalive::new().with_time(KEEPALIVE_TIME).with_interval(KEEPALIVE_INTERVAL);
        SockRef::from(self).set_tcp_keepalive(&keepalive)
    }
}

#[cfg(unix)]
impl Stream for UnixStream {
    common_functions!();

    fn peer(&self) -> Option<IpAddr> {
        None
    }

    fn make_interactive(&self) -> io::Result<()> {
        Ok(())
    }
}

/// Connects to a program that waits for clients.
///
/// - `remote`: the address of the program.
pub fn call(remote: SocketAddrV4) -> io::Result<Arc<dyn Stream>> {
    call_within(remote, CALL_LIMIT)
}

/// Connects to a program that waits for clients.
///
/// - `remote`: the address of the program.
/// - `limit`: the longest time to wait for the answer.
pub fn call_within(remote: SocketAddrV4, limit: Duration) -> io::Result<Arc<dyn Stream>> {
    let stream = TcpStream::connect_timeout(&remote.into(), limit)?;
    stream.set_read_timeout(Some(READ_LIMIT))?;
    Ok(Arc::new(stream))
}

/// The socket that waits for clients.
enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixListener, std::path::PathBuf),
}

impl Listener {
    /// Opens an address.
    ///
    /// - `address`: see [`Acceptor::bind`].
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

/// Returns true if an error only tells that there are no data yet.
///
/// - `error`: the error.
pub fn is_temporary(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// An open address. A thread accepts the clients until the value drops.
pub struct Acceptor {
    is_closed: Arc<AtomicBool>,
    waker: Waker,
    port: Option<u16>,
    /// The thread drops the other end after it closed the address.
    has_ended: Mutex<Receiver<()>>,
}

impl Acceptor {
    /// Opens an address and waits for clients in a different thread.
    ///
    /// - `address`: `port`, `host:port`, or the path of a Unix socket, which starts with `/`.
    /// - `on_client`: the thread calls this function for each client. The thread accepts the
    ///   next client after the function returns.
    pub fn bind(
        address: &str,
        mut on_client: impl FnMut(Arc<dyn Stream>) + Send + 'static,
    ) -> io::Result<Self> {
        let listener = Listener::bind(address)?;
        let (waker, port) = (listener.waker()?, listener.port());
        let is_closed = Arc::new(AtomicBool::new(false));
        let (sender, has_ended) = mpsc::channel::<()>();
        let must_end = Arc::clone(&is_closed);
        thread::Builder::new().name(format!("socket {address}")).spawn(move || {
            while !must_end.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok(_) if must_end.load(Ordering::Acquire) => break,
                    Ok(stream) => on_client(stream),
                    // An example is a host that has no more file descriptors.
                    Err(_) => thread::sleep(RETRY_INTERVAL),
                }
            }
            drop(listener);
            drop(sender);
        })?;
        Ok(Self { is_closed, waker, port, has_ended: Mutex::new(has_ended) })
    }

    /// Returns the TCP port. It is useful if the address had port 0, for which the host selects
    /// a port.
    pub fn port(&self) -> Option<u16> {
        self.port
    }
}

impl Drop for Acceptor {
    /// Closes the address.
    fn drop(&mut self) {
        self.is_closed.store(true, Ordering::Release);
        (self.waker)();
        // The next owner of the address needs it immediately. But the thread can wait for a
        // lock that the caller has. Thus this function does not wait without a limit.
        let has_ended = self.has_ended.get_mut().unwrap_or_else(PoisonError::into_inner);
        let _ = has_ended.recv_timeout(CLOSE_LIMIT);
    }
}
