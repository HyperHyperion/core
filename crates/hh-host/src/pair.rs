// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A connection between two emulators, which can start in any sequence.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};

use crate::acceptor::{Acceptor, READ_LIMIT, Stream, is_temporary};

/// The longest time to wait for the answer of the other side.
const CONNECT_LIMIT: Duration = Duration::from_secs(3);

/// The current connection.
type Current = Mutex<Option<Arc<dyn Stream>>>;

/// A connection with the same program on a different computer, or with a different port on the
/// same computer.
///
/// If the other side is there, this side connects to it. If not, this side waits until the
/// other side connects.
pub struct Pair {
    current: Arc<Current>,
    /// This side waits for the other side while the value exists.
    _acceptor: Option<Acceptor>,
}

impl Pair {
    /// Connects to the other side, or starts to wait for it.
    ///
    /// - `port`: the port of this side.
    /// - `remote`: the address of the other side.
    pub fn open(port: u16, remote: SocketAddrV4) -> io::Result<Self> {
        if let Ok(stream) = connect(port, remote) {
            let current: Arc<dyn Stream> = Arc::new(stream);
            return Ok(Self { current: Arc::new(Mutex::new(Some(current))), _acceptor: None });
        }
        let current = Arc::new(Current::default());
        let acceptor = Acceptor::bind(&port.to_string(), {
            let current = Arc::clone(&current);
            move |stream| {
                if stream.peer() == Some(IpAddr::V4(*remote.ip())) {
                    *lock(&current) = Some(stream);
                } else {
                    stream.close();
                }
            }
        })?;
        Ok(Self { current, _acceptor: Some(acceptor) })
    }

    /// Returns the connection, if the other side is there.
    fn stream(&self) -> Option<Arc<dyn Stream>> {
        lock(&self.current).clone()
    }

    /// Returns true if the other side is there.
    pub fn is_connected(&self) -> bool {
        lock(&self.current).is_some()
    }

    /// Reads data from the other side. If there are no data for a short time, the error is
    /// temporary: see [`is_temporary`].
    ///
    /// - `data`: the buffer.
    pub fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        self.operate(|stream| match stream.read(data)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            length => Ok(length),
        })
    }

    /// Writes data to the other side.
    ///
    /// - `data`: the data.
    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        self.operate(|stream| stream.write_all(data))
    }

    /// Uses the connection, and ends it after an error.
    ///
    /// - `operation`: reads or writes data.
    fn operate<T>(&self, operation: impl FnOnce(&dyn Stream) -> io::Result<T>) -> io::Result<T> {
        let stream = self.stream().ok_or(io::ErrorKind::NotConnected)?;
        let result = operation(&*stream);
        if result.as_ref().is_err_and(|error| !is_temporary(error)) {
            stream.close();
            // The other side possibly connected again.
            lock(&self.current).take_if(|current| Arc::ptr_eq(current, &stream));
        }
        result
    }
}

impl Drop for Pair {
    /// Closes the connection.
    fn drop(&mut self) {
        if let Some(stream) = lock(&self.current).take() {
            stream.close();
        }
    }
}

/// Locks the connection.
///
/// - `current`: the connection.
fn lock(current: &Current) -> MutexGuard<'_, Option<Arc<dyn Stream>>> {
    current.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Connects to the other side from a fixed port. Thus the other side can examine the port.
///
/// - `port`: the port of this side.
/// - `remote`: the address of the other side.
fn connect(port: u16, remote: SocketAddrV4) -> io::Result<TcpStream> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    // On Windows, this option would permit two programs to use the same port.
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    socket.connect_timeout(&SocketAddr::V4(remote).into(), CONNECT_LIMIT)?;
    socket.set_tcp_nodelay(true)?;
    socket.set_read_timeout(Some(READ_LIMIT))?;
    Ok(socket.into())
}

/// Finds the IPv4 address of a computer.
///
/// - `name`: the address, or the name of the computer.
/// - `port`: the port for the result.
pub fn resolve(name: &str, port: u16) -> io::Result<SocketAddrV4> {
    let mut addresses = (name, port).to_socket_addrs()?;
    let address = addresses.find_map(|address| match address {
        SocketAddr::V4(address) => Some(address),
        SocketAddr::V6(_) => None,
    });
    address.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the name has no IPv4 address"))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Returns two free ports.
    fn free_ports() -> (u16, u16) {
        let sockets = [(); 2].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
        let [first, second] = sockets.each_ref().map(|socket| socket.local_addr().unwrap().port());
        (first, second)
    }

    #[test]
    fn two_sides_find_each_other() {
        let (one, two) = free_ports();
        let first = Pair::open(one, resolve("127.0.0.1", two).unwrap()).unwrap();
        assert!(!first.is_connected());
        assert_eq!(first.write_all(b"x").unwrap_err().kind(), io::ErrorKind::NotConnected);
        let second = Pair::open(two, resolve("127.0.0.1", one).unwrap()).unwrap();
        assert!(second.is_connected());
        while !first.is_connected() {
            thread::yield_now();
        }
        first.write_all(b"data").unwrap();
        let mut buffer = [0; 8];
        assert_eq!(second.read(&mut buffer).unwrap(), 4);
        assert!(is_temporary(&second.read(&mut buffer).unwrap_err()));
        drop(second);
        assert_eq!(first.read(&mut buffer).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert!(!first.is_connected());
    }
}
