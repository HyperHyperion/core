// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A LAN adapter that exchanges Ethernet frames and commands with the program (LAN Channel
//! Station).
//!
//! The program writes a block with frames and commands. A command gets a reply, which goes to the
//! program together with the frames from the network. Each frame in a block starts with a header:
//! the position of the next frame, the type of the frame, and the port. The position zero is the
//! end of the block.

mod command;
mod table;

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use self::command::Code;
pub use self::table::{Connection, Port, Role, Table, TableError, prefix};
use super::ethernet::{self, Frame, MacAddress, Target};
use super::{AdapterConfig, HostNetwork, Inbox, Layer};

/// The number of ports of an adapter.
pub const PORTS: usize = 4;
/// The longest block for the program.
const LONGEST_BLOCK: usize = 0x5000;
/// The shortest block that the program can select as the longest one.
const SHORTEST_LIMIT: usize = 0x4000;
/// The length of the header of a frame in a block.
const HEADER: usize = 4;
/// The length of the number zero at the end of a block.
const END: usize = 2;
/// The type of a command.
const COMMAND: u8 = 0;
/// The type of an Ethernet frame.
const ETHERNET: u8 = 1;
/// The largest number of groups of computers from which the program can get frames.
const GROUPS: usize = 32;
/// The time between two examinations if the program stopped the command.
const STOP_INTERVAL: Duration = Duration::from_millis(50);

/// The reason why the adapter cannot do a command to write.
#[derive(Debug)]
pub enum WriteError {
    /// The frame at a position in the block is not correct.
    Block(usize),
    /// The adapter does not have this type of frames.
    Type(u8),
    /// The host does not accept a frame.
    Host(io::Error),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block(at) => write!(f, "the frame at position {at} of the block is incorrect"),
            Self::Type(number) => write!(f, "the adapter does not have frames of type {number}"),
            Self::Host(error) => write!(f, "cannot send data: {error}"),
        }
    }
}

impl Error for WriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Host(error) => Some(error),
            _ => None,
        }
    }
}

/// The state of a port.
#[derive(Default)]
struct PortState {
    /// The address of the program.
    mac: OnceLock<MacAddress>,
    /// The groups of computers from which the program wants frames.
    groups: Mutex<BTreeSet<MacAddress>>,
}

impl PortState {
    /// Returns the address of the program. It is zero until the adapter of the host is open.
    fn mac(&self) -> MacAddress {
        self.mac.get().copied().unwrap_or_default()
    }

    /// Adds a group of computers. It returns false if there are too many groups.
    ///
    /// - `group`: the address of the group.
    fn join(&self, group: MacAddress) -> bool {
        let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
        let can_join = groups.len() < GROUPS || groups.contains(&group);
        if can_join {
            groups.insert(group);
        }
        can_join
    }

    /// Removes a group of computers.
    ///
    /// - `group`: the address of the group.
    fn leave(&self, group: MacAddress) {
        self.groups.lock().unwrap_or_else(PoisonError::into_inner).remove(&group);
    }

    /// Returns true if the program wants the frames of a group. A program that selects no groups
    /// gets all frames.
    ///
    /// - `group`: the address of the group.
    fn wants(&self, group: MacAddress) -> bool {
        let groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
        groups.is_empty() || groups.contains(&group)
    }
}

/// The state of a connection.
struct ConnectionState {
    config: Connection,
    inbox: Inbox,
    /// The program sent the command to start the connection.
    has_started: AtomicBool,
    /// The program sent the command to start the network.
    has_network: AtomicBool,
}

impl ConnectionState {
    /// Makes the state of a connection that the program does not use yet.
    ///
    /// - `config`: the properties of the connection.
    fn new(config: Connection) -> Self {
        Self {
            config,
            inbox: Inbox::new(LONGEST_BLOCK - END),
            has_started: AtomicBool::new(false),
            has_network: AtomicBool::new(false),
        }
    }

    /// Returns true if the program wants frames.
    fn is_ready(&self) -> bool {
        self.has_started.load(Ordering::Acquire) && self.has_network.load(Ordering::Acquire)
    }
}

/// Adds a frame to a block.
///
/// - `block`: the block. It must not become longer than 65535 bytes.
/// - `kind`: the type of the frame.
/// - `port`: the port.
/// - `data`: the frame.
fn append(block: &mut Vec<u8>, kind: u8, port: u8, data: &[u8]) {
    let next = u16::try_from(block.len() + HEADER + data.len()).expect("the block is short");
    let [high, low] = next.to_be_bytes();
    block.extend([high, low, kind, port]);
    block.extend_from_slice(data);
}

/// The part of an adapter that has no connection with the host.
struct Exchange {
    ports: [PortState; PORTS],
    connections: Vec<ConnectionState>,
}

impl Exchange {
    /// Makes the state of a new adapter.
    ///
    /// - `table`: the connections.
    fn new(table: &Table) -> Self {
        Self {
            ports: Default::default(),
            connections: table.connections.iter().copied().map(ConnectionState::new).collect(),
        }
    }

    /// Finds the connection that gets a frame.
    ///
    /// - `port`: the port.
    /// - `target`: the information in the frame.
    fn find(&self, port: usize, target: Target) -> Option<&ConnectionState> {
        let find = |is_correct: &dyn Fn(&Connection) -> bool| {
            self.connections.iter().find(|connection| {
                connection.config.port == port
                    && is_correct(&connection.config)
                    && connection.is_ready()
            })
        };
        let exact = match target {
            Target::Ip(address) => find(&|config| config.address == Some(address)),
            Target::Adapter(address) if address == self.ports[port].mac() => find(&|_| true),
            Target::Sna => return None,
            _ => None,
        };
        let by_role = |role| find(&|config| config.role == role);
        exact.or_else(|| by_role(Role::Primary)).or_else(|| by_role(Role::Secondary))
    }

    /// Gives a frame from the network to the program. It waits if the program is too slow.
    ///
    /// - `port`: the port.
    /// - `data`: the frame.
    fn deliver(&self, port: usize, data: &[u8]) {
        let Some(frame) = Frame::new(data) else { return };
        if frame.ipv4_group().is_some_and(|group| !self.ports[port].wants(group)) {
            return;
        }
        if let Some(connection) = self.find(port, frame.target()) {
            // The inbox refuses frames that are too long for a block.
            let add = |block: &mut Vec<u8>| append(block, ETHERNET, port as u8, data);
            connection.inbox.add(HEADER + data.len(), add);
        }
    }

    /// Does a command to write.
    ///
    /// - `connection`: the position of the connection.
    /// - `block`: the block. The function completes the frames in it.
    /// - `is_stopped`: returns true if the program stopped the command.
    /// - `send`: sends a frame to the host.
    fn write(
        &self,
        connection: usize,
        block: &mut [u8],
        is_stopped: &dyn Fn() -> bool,
        mut send: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), WriteError> {
        let connection = &self.connections[connection];
        let mut at = 0;
        while at < block.len() {
            let error = WriteError::Block(at);
            let Some(&[high, low]) = block[at..].first_chunk() else { return Err(error) };
            let next = usize::from(u16::from_be_bytes([high, low]));
            if next == 0 {
                break;
            }
            let Some(frame) = block.get_mut(at..next) else { return Err(error) };
            let Some((&mut [_, _, kind, slot], data)) = frame.split_first_chunk_mut::<HEADER>()
            else {
                return Err(error);
            };
            match kind {
                ETHERNET => {
                    if Frame::new(data).is_none() {
                        return Err(error);
                    }
                    let mac = self.ports[connection.config.port].mac();
                    ethernet::complete_source(data, mac);
                    ethernet::complete_checksums(data);
                    match send(data) {
                        // This is the same as a cable that is not connected. The frame is lost.
                        Err(error) if error.kind() == io::ErrorKind::NetworkDown => {}
                        result => result.map_err(WriteError::Host)?,
                    }
                }
                COMMAND => self.command(connection, slot, data, is_stopped).ok_or(error)?,
                other => return Err(WriteError::Type(other)),
            }
            at = next;
        }
        Ok(())
    }

    /// Does a command and sends the reply. The result is `None` if the command is too short.
    ///
    /// - `connection`: the connection.
    /// - `slot`: the port in the header, which the reply also has.
    /// - `data`: the command, without its header.
    /// - `is_stopped`: returns true if the program stopped the command to write.
    fn command(
        &self,
        connection: &ConnectionState,
        slot: u8,
        data: &[u8],
        is_stopped: &dyn Fn() -> bool,
    ) -> Option<()> {
        let port = connection.config.port;
        let command = command::Command::new(data)?;
        if command.is_from_network() {
            return Some(());
        }
        let code = command.code();
        let mut reply = command.reply();
        match code {
            Code::Startup => {
                // Old frames and replies are not for the program that starts now.
                connection.inbox.clear();
                let limit = command.longest_block();
                if (SHORTEST_LIMIT..=LONGEST_BLOCK).contains(&limit) {
                    connection.inbox.set_limit(limit - END);
                }
                reply.set_port(port);
            }
            Code::Shutdown => {
                connection.has_started.store(false, Ordering::Release);
                connection.inbox.clear();
                reply.set_port(port);
            }
            Code::StopNetwork => connection.has_network.store(false, Ordering::Release),
            Code::StartNetwork => {}
            Code::QueryAssists => reply.set_assists(GROUPS),
            Code::Statistics => reply.set_mac(self.ports[port].mac()),
            Code::JoinGroups => {
                let results = command.groups().map(|group| self.ports[port].join(group));
                // The adapter adds all groups that it can.
                if results.filter(|is_correct| !is_correct).count() > 0 {
                    reply.fail();
                }
            }
            Code::LeaveGroups => command.groups().for_each(|group| self.ports[port].leave(group)),
            Code::Other => reply.set_port(port),
        }
        let reply = reply.data();
        let length = HEADER + reply.len();
        let add = |block: &mut Vec<u8>| append(block, COMMAND, slot, reply);
        while !connection.inbox.add_within(length, STOP_INTERVAL, add) && !is_stopped() {}
        // The program must get the reply before the first frame.
        match code {
            Code::Startup => connection.has_started.store(true, Ordering::Release),
            Code::StartNetwork => connection.has_network.store(true, Ordering::Release),
            _ => {}
        }
        Some(())
    }
}

/// The properties of an adapter.
#[derive(Clone, Debug, Default)]
pub struct StationConfig {
    /// The connections and the ports.
    pub table: Table,
    /// The name of the host adapter for port 0.
    pub name: Option<String>,
    /// The user prepared the host adapter for port 0. See [`AdapterConfig::is_prepared`].
    pub is_prepared: bool,
}

impl StationConfig {
    /// Makes the properties of the host adapter for a port.
    ///
    /// - `port`: the port.
    fn host(&self, port: usize) -> AdapterConfig {
        let properties = &self.table.ports[port];
        let mut config = AdapterConfig::new(Layer::Ethernet);
        config.mac = properties.mac.map(|mac| mac.0);
        config.routes = properties.routes.clone();
        let connections = self.table.connections.iter().filter(|other| other.port == port);
        config.routes.extend(connections.filter_map(|other| Some((other.address?, 32))));
        if port == 0 {
            config.name.clone_from(&self.name);
            config.is_prepared = self.is_prepared;
        }
        config
    }
}

/// An adapter with its connections to the host.
pub struct Station {
    exchange: Arc<Exchange>,
    /// The host adapter of each port. A port that the program does not use has none.
    networks: [Option<HostNetwork>; PORTS],
}

impl Station {
    /// Opens an adapter.
    ///
    /// - `config`: the properties.
    pub fn open(config: &StationConfig) -> io::Result<Self> {
        let mut station =
            Self { exchange: Arc::new(Exchange::new(&config.table)), networks: Default::default() };
        for port in 0..PORTS {
            if config.table.connections.iter().any(|connection| connection.port == port) {
                let exchange = Arc::clone(&station.exchange);
                let network =
                    HostNetwork::open(&config.host(port), move |data| exchange.deliver(port, data));
                let network = network?;
                // The host and the program must have different addresses.
                let mac = MacAddress(network.mac()?).next();
                let _ = station.exchange.ports[port].mac.set(mac);
                station.networks[port] = Some(network);
            }
        }
        Ok(station)
    }

    /// Returns the position of the connection to which a device belongs.
    ///
    /// - `device`: the number of the device.
    pub fn find(&self, device: u16) -> Option<usize> {
        self.exchange.connections.iter().position(|connection| connection.config.has(device))
    }

    /// Does a command to write.
    ///
    /// - `connection`: the position of the connection.
    /// - `block`: the block. The function completes the frames in it.
    /// - `is_stopped`: returns true if the program stopped the command.
    pub fn write(
        &self,
        connection: usize,
        block: &mut [u8],
        is_stopped: &dyn Fn() -> bool,
    ) -> Result<(), WriteError> {
        let port = self.exchange.connections[connection].config.port;
        let network = self.networks[port].as_ref().expect("the port of a connection is open");
        self.exchange.write(connection, block, is_stopped, |data| network.send(data))
    }

    /// Gets a block for the program. It returns false if nothing arrives in a given time.
    ///
    /// - `connection`: the position of the connection.
    /// - `block`: the area for the block. The function replaces its contents.
    /// - `limit`: the time to wait.
    pub fn read(&self, connection: usize, block: &mut Vec<u8>, limit: Duration) -> bool {
        let has_data = self.exchange.connections[connection].inbox.take(block, limit);
        if has_data {
            block.extend([0; END]);
        }
        has_data
    }

    /// Describes a connection for the operator.
    ///
    /// - `connection`: the position of the connection.
    pub fn describe(&self, connection: usize) -> String {
        let Connection { port, role, address, .. } = self.exchange.connections[connection].config;
        let role = match role {
            Role::Usual => "",
            Role::Primary => " primary",
            Role::Secondary => " secondary",
        };
        let mut text = format!("port {port}{role}");
        if let Some(address) = address {
            text += &format!(" {address}");
        }
        if let Some(network) = &self.networks[port] {
            text += &format!(" ({})", network.name());
            if let Some(error) = network.error() {
                text += &format!(" (error: {error})");
            }
        }
        text
    }
}

impl Drop for Station {
    /// Stops the threads that receive the frames. They possibly wait for space.
    fn drop(&mut self) {
        for connection in &self.exchange.connections {
            connection.inbox.close();
        }
    }
}

#[cfg(test)]
mod tests;
