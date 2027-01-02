// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Links between the devices of two emulators. A link has the format of Hyperion.
//!
//! A link has two TCP connections, one for each direction. Each side waits for the other one at
//! its port, and connects to the port of the other side. Many links can use the same port. Thus
//! the first message of a connection tells to which link it belongs.

use std::io;
use std::net::{IpAddr, SocketAddr, SocketAddrV4, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::acceptor::{Acceptor, READ_LIMIT, Stream, is_temporary};

/// The number of bytes before the data of a message.
pub const HEADER_SIZE: usize = 16;
/// The largest number of bytes in a message. Its length has 16 bits.
pub const LONGEST_MESSAGE: usize = 0xFFFF;

/// The longest time to wait until the other side accepts a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
/// The time between two attempts to connect.
const CONNECT_INTERVAL: Duration = Duration::from_millis(500);
/// The longest time to wait for the first message of a connection.
const FIRST_LIMIT: Duration = Duration::from_secs(3);
/// The longest time to wait until the host accepts data.
const WRITE_LIMIT: Duration = Duration::from_secs(5);
/// The time to examine if a connection ended.
const END_LIMIT: Duration = Duration::from_millis(1);
/// The first bytes of a connection, if the side that connects can already receive.
const CAN_RECEIVE: u16 = 0x8001;

/// The name of a link, and the properties of its messages.
#[derive(Clone, Debug)]
pub struct LinkConfig {
    /// The port at which this side waits.
    pub port: u16,
    /// The address at which the other side waits.
    pub remote: SocketAddrV4,
    /// The channel subsystem and the number of the device on this side.
    pub device: (u8, u16),
    /// The number of the device on the other side. If it is `None`, no other device of the other
    /// side can use the same port.
    pub remote_device: Option<u16>,
    /// The smallest number of bytes in a message, 16 or more.
    pub smallest: usize,
}

/// A message of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message<'a> {
    /// The command of the device.
    pub code: u8,
    /// The state of the device.
    pub state: u8,
    /// The number of bytes that the program gave to the command.
    pub count: u16,
    /// The data. They are zero if the command sends no data.
    pub data: &'a [u8],
}

/// The device that uses a link. A thread of the link calls the functions.
pub trait LinkUser: Send + Sync {
    /// The other side connected.
    ///
    /// - `is_first`: this side has the priority if the two sides send at the same time.
    fn connect(&self, is_first: bool);

    /// The other side sent a message.
    ///
    /// - `message`: the message.
    fn receive(&self, message: Message<'_>);

    /// The link lost its connections. It connects again automatically.
    fn lose(&self);
}

/// The ports of a machine at which its links wait.
#[derive(Default)]
pub struct LinkServer(Mutex<Vec<Weak<Port>>>);

/// The links that wait at a port.
type Waiting = Arc<Mutex<Vec<Weak<Inner>>>>;

/// A port at which one or more links wait.
struct Port {
    number: u16,
    links: Waiting,
    /// The port is open while this value exists.
    _acceptor: Acceptor,
}

impl LinkServer {
    /// Makes a link. It connects after a call of [`Link::start`].
    ///
    /// - `config`: the name and the properties.
    pub fn open(&self, config: LinkConfig) -> io::Result<Link> {
        let mut ports = lock(&self.0);
        ports.retain(|port| port.strong_count() > 0);
        let found = ports.iter().filter_map(Weak::upgrade).find(|port| port.number == config.port);
        let port = match found {
            Some(port) => port,
            None => {
                let port = Arc::new(Port::open(config.port)?);
                ports.push(Arc::downgrade(&port));
                port
            }
        };
        Ok(Link { inner: Arc::new(Inner::new(config)), port })
    }
}

impl Port {
    /// Opens a port, and accepts connections for the links.
    ///
    /// - `number`: the port.
    fn open(number: u16) -> io::Result<Self> {
        let links = Waiting::default();
        let acceptor = Acceptor::bind(&number.to_string(), {
            let links = Arc::clone(&links);
            move |stream| {
                let links = Arc::clone(&links);
                // The program of the other side then finds that the connection ended.
                let _ = thread::Builder::new()
                    .name(format!("link {number}"))
                    .spawn(move || serve(&links, stream));
            }
        })?;
        Ok(Self { number, links, _acceptor: acceptor })
    }
}

/// The connections of a link.
#[derive(Default)]
struct Connections {
    incoming: Option<Arc<dyn Stream>>,
    outgoing: Option<Arc<dyn Stream>>,
    /// The connection that a new outgoing one replaced. If this side closes it immediately, the
    /// other side possibly finds its end before it gets the new one.
    replaced: Option<Arc<dyn Stream>>,
    /// This side must connect again.
    must_connect: bool,
    /// The link does not exist anymore.
    is_closed: bool,
}

impl Connections {
    /// Closes all connections.
    fn close(&mut self) {
        let all = [self.incoming.take(), self.outgoing.take(), self.replaced.take()];
        all.iter().flatten().for_each(|stream| stream.close());
        self.must_connect = true;
    }
}

/// The part of a link that its threads use.
struct Inner {
    config: LinkConfig,
    user: OnceLock<Weak<dyn LinkUser>>,
    connections: Mutex<Connections>,
    /// A connection is necessary, or the link closed.
    changed: Condvar,
    /// The number of the last message.
    sequence: Mutex<u16>,
}

/// One side of a link.
pub struct Link {
    inner: Arc<Inner>,
    port: Arc<Port>,
}

impl Link {
    /// Starts to connect.
    ///
    /// - `user`: the device.
    pub fn start(&self, user: Weak<dyn LinkUser>) -> io::Result<()> {
        if self.inner.user.set(user).is_err() {
            return Ok(());
        }
        let mut links = lock(&self.port.links);
        links.retain(|link| link.strong_count() > 0);
        links.push(Arc::downgrade(&self.inner));
        drop(links);
        let inner = Arc::clone(&self.inner);
        let name = format!("connect {}", self.inner.config.remote);
        thread::Builder::new().name(name).spawn(move || inner.keep_connected())?;
        Ok(())
    }

    /// Returns true if the link can send and receive.
    pub fn is_connected(&self) -> bool {
        let connections = lock(&self.inner.connections);
        connections.incoming.is_some() && connections.outgoing.is_some()
    }

    /// Sends a message. Do not send two messages at the same time. After an error, the link
    /// connects again.
    ///
    /// - `message`: the message. Its data have not more than [`LONGEST_MESSAGE`] bytes, less the
    ///   header.
    pub fn send(&self, message: Message<'_>) -> io::Result<()> {
        let stream = {
            let connections = lock(&self.inner.connections);
            let can_send = connections.incoming.is_some();
            connections.outgoing.clone().filter(|_| can_send)
        };
        let stream = stream.ok_or(io::ErrorKind::NotConnected)?;
        let mut bytes = self.inner.header(message.data.len())?;
        (bytes[0], bytes[1]) = (message.code, message.state);
        bytes[2..4].copy_from_slice(&message.count.to_le_bytes());
        {
            let mut sequence = lock(&self.inner.sequence);
            *sequence = sequence.wrapping_add(1);
            bytes[4..6].copy_from_slice(&sequence.to_le_bytes());
        }
        bytes[HEADER_SIZE..][..message.data.len()].copy_from_slice(message.data);
        stream.write_all(&bytes).inspect_err(|_| {
            // The thread that receives finds the end, and tells it to the device.
            let incoming = lock(&self.inner.connections).incoming.clone();
            incoming.iter().for_each(|stream| stream.close());
        })
    }
}

impl Drop for Link {
    /// Closes the connections.
    fn drop(&mut self) {
        let mut connections = lock(&self.inner.connections);
        connections.is_closed = true;
        connections.close();
        self.inner.changed.notify_all();
    }
}

impl Inner {
    /// Makes a link without connections.
    ///
    /// - `config`: the name and the properties.
    fn new(config: LinkConfig) -> Self {
        let connections = Connections { must_connect: true, ..Connections::default() };
        let (user, changed) = (OnceLock::new(), Condvar::new());
        // With Hyperion, a part of the device number is in the sequence number.
        let device = config.device.1;
        let sequence = Mutex::new(device << 2 & 0xC000 | device << 12 & 0x3000);
        Self { config, user, connections: Mutex::new(connections), changed, sequence }
    }

    /// Makes the bytes of a message. The first eight bytes and the data are zero.
    ///
    /// - `length`: the number of data bytes.
    fn header(&self, length: usize) -> io::Result<Vec<u8>> {
        let size = self.config.smallest.max(HEADER_SIZE + length);
        let field = u16::try_from(size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the message is too long"))?;
        let mut bytes = vec![0; size];
        let (set, device) = self.config.device;
        bytes[8..10].copy_from_slice(&field.to_le_bytes());
        bytes[10..12].copy_from_slice(&device.to_le_bytes());
        bytes[12..14].copy_from_slice(&subsystem(set).to_le_bytes());
        Ok(bytes)
    }

    /// Calls a function of the device, if it still exists.
    ///
    /// - `action`: calls the function.
    fn tell(&self, action: impl FnOnce(&dyn LinkUser)) {
        if let Some(user) = self.user.get().and_then(Weak::upgrade) {
            action(&*user);
        }
    }

    /// Connects to the other side each time this is necessary, until the link closes.
    fn keep_connected(&self) {
        loop {
            let connections = lock(&self.connections);
            let connections = self
                .changed
                .wait_while(connections, |state| !state.must_connect && !state.is_closed)
                .unwrap_or_else(PoisonError::into_inner);
            if connections.is_closed {
                return;
            }
            let can_receive = connections.incoming.is_some();
            drop(connections);
            let result = self.connect(can_receive);
            let mut connections = lock(&self.connections);
            if connections.is_closed {
                result.iter().for_each(|stream| stream.close());
                return;
            }
            match result {
                Ok(stream) => {
                    connections.must_connect = false;
                    connections.replaced = connections.outgoing.replace(stream);
                }
                Err(_) => {
                    let wait = self.changed.wait_timeout_while(
                        connections,
                        CONNECT_INTERVAL,
                        |connections| !connections.is_closed,
                    );
                    drop(wait);
                }
            }
        }
    }

    /// Connects to the other side, and sends the first message.
    ///
    /// - `can_receive`: the other side already connected to this side.
    fn connect(&self, can_receive: bool) -> io::Result<Arc<dyn Stream>> {
        let stream = TcpStream::connect_timeout(&self.config.remote.into(), CONNECT_LIMIT)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(WRITE_LIMIT))?;
        stream.set_read_timeout(Some(END_LIMIT))?;
        let mut first = self.header(0)?;
        if can_receive {
            first[..2].copy_from_slice(&CAN_RECEIVE.to_le_bytes());
        }
        first[2..4].copy_from_slice(&self.config.port.to_le_bytes());
        first[4..8].copy_from_slice(&self.config.remote.ip().octets());
        Stream::write_all(&stream, &first)?;
        Ok(Arc::new(stream))
    }

    /// Returns true if a connection is for this link.
    ///
    /// - `peer`: the address of the other side.
    /// - `first`: the first message.
    fn matches(&self, peer: IpAddr, first: &[u8]) -> bool {
        let config = &self.config;
        SocketAddr::new(peer, number(first, 2)) == SocketAddr::V4(config.remote)
            && config.remote_device.is_none_or(|device| device == number(first, 10))
    }

    /// Returns true if this side has the priority. The other side calculates the opposite.
    ///
    /// - `first`: the first message of the other side. It contains the address of this side, as
    ///   the other side knows it.
    fn is_first(&self, first: &[u8]) -> bool {
        // Hyperion compares the addresses in the sequence of the bytes of the host.
        let address = |octets| u32::from_le_bytes(octets);
        let this = address([first[4], first[5], first[6], first[7]]);
        let other = address(self.config.remote.ip().octets());
        let (set, device) = self.config.device;
        let others = (number(first, 12), number(first, 10));
        // Hyperion does not compare the ports. Then the two sides can have a low priority, and
        // the two programs must try again.
        this.cmp(&other)
            .then(others.cmp(&(subsystem(set), device)))
            .then(self.config.remote.port().cmp(&self.config.port))
            .is_gt()
    }

    /// Gets the messages of the other side until the connection ends.
    ///
    /// - `stream`: the connection.
    /// - `first`: the first message.
    fn receive(&self, stream: Arc<dyn Stream>, first: &[u8]) {
        let is_new = {
            let mut connections = lock(&self.connections);
            if connections.is_closed {
                return stream.close();
            }
            let old = connections.incoming.replace(Arc::clone(&stream));
            old.iter().for_each(|old| old.close());
            let is_new = number(first, 0) != CAN_RECEIVE;
            // If the other side started again, it does not have the connection of this side.
            // But at the first start, it possibly did not accept this connection yet.
            let is_lost =
                is_new && (old.is_some() || connections.outgoing.as_ref().is_some_and(has_ended));
            if is_lost {
                connections.must_connect = true;
                self.changed.notify_all();
            }
            is_new && old.is_some()
        };
        if is_new {
            self.tell(|user| user.lose());
        }
        self.tell(|user| user.connect(self.is_first(first)));
        while let Ok(bytes) = read_message(&*stream, None) {
            let (header, data) = bytes.split_at(HEADER_SIZE);
            let count = number(header, 2);
            let data = &data[..data.len().min(count.into())];
            self.tell(|user| {
                user.receive(Message { code: header[0], state: header[1], count, data });
            });
        }
        stream.close();
        let mut connections = lock(&self.connections);
        let is_current =
            connections.incoming.as_ref().is_some_and(|current| Arc::ptr_eq(current, &stream));
        if is_current {
            connections.close();
            self.changed.notify_all();
            drop(connections);
            self.tell(|user| user.lose());
        }
    }
}

/// Finds the link for a new connection, and uses it until the connection ends.
///
/// - `links`: the links of the port.
/// - `stream`: the connection.
fn serve(links: &Waiting, stream: Arc<dyn Stream>) {
    let (Some(peer), Ok(first)) =
        (stream.peer(), read_message(&*stream, Some(Instant::now() + FIRST_LIMIT)))
    else {
        return stream.close();
    };
    let link = lock(links).iter().filter_map(Weak::upgrade).find(|link| link.matches(peer, &first));
    match link {
        Some(link) => link.receive(stream, &first),
        None => stream.close(),
    }
}

/// Returns true if the other side closed a connection on which it sends nothing.
///
/// - `stream`: the connection.
fn has_ended(stream: &Arc<dyn Stream>) -> bool {
    stream.read(&mut [0]).map_or_else(|error| !is_temporary(&error), |_| true)
}

/// Reads one message with its header.
///
/// - `stream`: the connection.
/// - `deadline`: the time at which the function stops, or `None` to wait until the connection
///   ends.
fn read_message(stream: &dyn Stream, deadline: Option<Instant>) -> io::Result<Vec<u8>> {
    let mut message = vec![0; HEADER_SIZE];
    fill(stream, &mut message, deadline)?;
    let length = usize::from(number(&message, 8));
    if length < HEADER_SIZE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    message.resize(length, 0);
    fill(stream, &mut message[HEADER_SIZE..], deadline)?;
    Ok(message)
}

/// Fills a buffer.
///
/// - `stream`: the connection.
/// - `buffer`: the buffer.
/// - `deadline`: see [`read_message`].
fn fill(stream: &dyn Stream, buffer: &mut [u8], deadline: Option<Instant>) -> io::Result<()> {
    debug_assert!(READ_LIMIT < FIRST_LIMIT);
    let mut done = 0;
    while done < buffer.len() {
        match stream.read(&mut buffer[done..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => done += count,
            Err(error) if !is_temporary(&error) => return Err(error),
            Err(error) if deadline.is_some_and(|deadline| Instant::now() > deadline) => {
                return Err(error);
            }
            Err(_) => {}
        }
    }
    Ok(())
}

/// Returns a number of a message.
///
/// - `message`: the message.
/// - `position`: the position of the number.
fn number(message: &[u8], position: usize) -> u16 {
    u16::from_le_bytes([message[position], message[position + 1]])
}

/// Returns the identifier of a channel subsystem.
///
/// - `set`: the number of the channel subsystem.
fn subsystem(set: u8) -> u16 {
    u16::from(set) << 1 | 1
}

/// Locks a value.
///
/// - `value`: the value.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

    /// An event of a link.
    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Connected(bool),
        Received(u8, u8, u16, Vec<u8>),
        Lost,
    }

    /// A device that gives the events to the test.
    struct User(Mutex<Sender<Event>>);

    impl User {
        fn tell(&self, event: Event) {
            let _ = lock(&self.0).send(event);
        }
    }

    impl LinkUser for User {
        fn connect(&self, is_first: bool) {
            self.tell(Event::Connected(is_first));
        }

        fn receive(&self, message: Message<'_>) {
            let Message { code, state, count, data } = message;
            self.tell(Event::Received(code, state, count, data.to_vec()));
        }

        fn lose(&self) {
            self.tell(Event::Lost);
        }
    }

    /// One side of a link.
    struct Side {
        link: Link,
        events: Receiver<Event>,
        _user: Arc<User>,
    }

    /// Makes one side of a link on this computer.
    fn side(server: &LinkServer, ports: (u16, u16), device: u16, other: u16) -> Side {
        let config = LinkConfig {
            port: ports.0,
            remote: SocketAddrV4::new(Ipv4Addr::LOCALHOST, ports.1),
            device: (0, device),
            remote_device: Some(other),
            smallest: 20,
        };
        let (sender, events) = channel();
        let user = Arc::new(User(Mutex::new(sender)));
        let link = server.open(config).unwrap();
        let weak: Weak<User> = Arc::downgrade(&user);
        link.start(weak).unwrap();
        Side { link, events, _user: user }
    }

    /// Returns a free port. The host does not use these numbers for outgoing connections, and
    /// thus a different test cannot take the port.
    fn free_port() -> u16 {
        static NEXT: AtomicU16 = AtomicU16::new(23_000);
        loop {
            let port = NEXT.fetch_add(1, Ordering::Relaxed);
            if TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok() {
                return port;
            }
        }
    }

    impl Side {
        /// Waits until the link can send and receive, and returns true if it has the priority.
        fn wait(&self) -> bool {
            let is_first = loop {
                if let Event::Connected(is_first) = self.next() {
                    break is_first;
                }
            };
            while !self.link.is_connected() {
                thread::yield_now();
            }
            is_first
        }

        /// Waits for an event.
        fn next(&self) -> Event {
            self.events.recv_timeout(Duration::from_secs(20)).unwrap()
        }
    }

    #[test]
    fn links_can_use_the_same_port() {
        let (server, port) = (LinkServer::default(), free_port());
        let pairs = [(0xE40, 0xE41), (0xE42, 0xE43)].map(|(one, two)| {
            (side(&server, (port, port), one, two), side(&server, (port, port), two, one))
        });
        for (one, two) in &pairs {
            assert_eq!((one.wait(), two.wait()), (true, false));
            let message = Message { code: 1, state: 3, count: 6, data: b"longer" };
            one.link.send(message).unwrap();
            two.link.send(Message { code: 2, state: 4, count: 9, data: b"" }).unwrap();
            let received = |side: &Side| loop {
                if let Event::Received(code, state, count, data) = side.next() {
                    break (code, state, count, data);
                }
            };
            assert_eq!(received(two), (1, 3, 6, b"longer".to_vec()));
            // The data of a short message contain the bytes that fill it.
            assert_eq!(received(one), (2, 4, 9, vec![0; 4]));
        }
    }

    #[test]
    fn a_link_connects_again() {
        let (server, ports) = (LinkServer::default(), (free_port(), free_port()));
        let one = side(&server, ports, 0xE40, 0xE40);
        for _ in 0..2 {
            let two = side(&server, (ports.1, ports.0), 0xE40, 0xE40);
            one.wait();
            two.wait();
            drop(two);
            while one.next() != Event::Lost {}
            assert!(!one.link.is_connected());
        }
    }
}
