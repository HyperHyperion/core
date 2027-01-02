// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// QETH.H       (C) Copyright Jan Jaeger,   2010-2012
// Translated to Rust from qeth.c and qeth.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A network card with data queues (Open Systems Adapter).
//!
//! The program uses three devices. It writes messages to one of them, and reads the answers from
//! a different one. The third device has the data queues. This module contains the functions of
//! the card that do not depend on the channel.
//!
//! The card moves Ethernet frames (layer 2) or IP packets (layer 3). The program selects this
//! with a message. Thus the card opens the adapter of the host only then.

mod addresses;
mod command;
mod message;
mod packet;
mod protocol;

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::Duration;

use self::addresses::{Address, Addresses, Refusal};
use self::packet::{HEADER, Output};
use self::protocol::{Answer, Protocol};
use super::ethernet::{self, MacAddress};
use super::{AdapterConfig, HostNetwork, Inbox, Layer};

/// The size of the area for the packets that the program did not get yet.
const INBOX: usize = 0x10_0000;
/// The size of the length before each packet in this area.
const LENGTH: usize = 2;
/// The longest packet, without its header.
const LONGEST_PACKET: usize = u16::MAX as usize - HEADER;

/// The reason why the card does not answer a message.
#[derive(Debug)]
pub enum Problem {
    /// The message is too short.
    TooShort,
    /// The card does not have a type of blocks.
    Block(u32),
    /// The card does not have a type of messages.
    Message(u8),
    /// The card does not have a function.
    Function(u8),
    /// A necessary field is not there.
    NoField(u8),
    /// The type of the identification is not correct.
    Identification(u16),
    /// The card does not have a port.
    Port(u8),
    /// The host cannot open the adapter.
    Host(io::Error),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => f.write_str("the message of the program is too short"),
            Self::Block(start) => write!(f, "the card does not have blocks of type {start:08X}"),
            Self::Message(kind) => write!(f, "the card does not have messages of type {kind:02X}"),
            Self::Function(code) => write!(f, "the card does not have the function {code:02X}"),
            Self::NoField(kind) => write!(f, "the message does not have the field {kind:02X}"),
            Self::Identification(kind) => {
                write!(f, "the identification of the program has the type {kind:04X}")
            }
            Self::Port(port) => write!(f, "the card does not have port {port}"),
            Self::Host(error) => error.fmt(f),
        }
    }
}

impl Error for Problem {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Host(error) => Some(error),
            _ => None,
        }
    }
}

/// The functions of the card that the messages of the program use.
trait Card {
    /// Opens the adapter of the host, and returns the maximum length of an IP packet.
    ///
    /// - `layer`: the type of data that the program wants.
    fn open(&self, layer: Layer) -> io::Result<u16>;

    /// Starts or stops the network.
    ///
    /// - `is_started`: the program wants data.
    fn start(&self, is_started: bool);

    /// Returns the Ethernet address that the card gives to the program.
    fn mac(&self) -> MacAddress;

    /// Registers an address of the program.
    ///
    /// - `address`: the address.
    fn add(&self, address: Address) -> Result<(), Refusal>;

    /// Removes an address of the program. It returns false if the card did not have it.
    ///
    /// - `address`: the address.
    fn remove(&self, address: Address) -> bool;

    /// Starts or stops the transmission of all frames to the program.
    ///
    /// - `is_wanted`: the program wants all frames.
    fn accept_all(&self, is_wanted: bool);
}

/// The properties of a card.
#[derive(Clone, Debug, Default)]
pub struct CardConfig {
    /// The name of the adapter on the host.
    pub name: Option<String>,
    /// The maximum length of an IP packet. If there is none, it is the usual one.
    pub mtu: Option<u16>,
    /// The Ethernet address that the card gives to the program. If there is none, the card makes
    /// one.
    pub mac: Option<MacAddress>,
    /// The addresses of the host on the network, with their prefix lengths.
    pub addresses: Vec<(IpAddr, u8)>,
    /// The number of the first device. The card uses it to make Ethernet addresses.
    pub device: u16,
}

impl CardConfig {
    /// Returns true if the user prepared the adapter. Then the configuration has only its name.
    fn is_prepared(&self) -> bool {
        self.name.is_some() && self.mtu.is_none() && self.mac.is_none() && self.addresses.is_empty()
    }

    /// Makes the properties of the adapter of the host.
    ///
    /// - `layer`: the type of data.
    fn host(&self, layer: Layer) -> AdapterConfig {
        AdapterConfig {
            name: self.name.clone(),
            mtu: self.mtu.unwrap_or(AdapterConfig::DEFAULT_MTU),
            addresses: self.addresses.clone(),
            is_prepared: self.is_prepared(),
            ..AdapterConfig::new(layer)
        }
    }

    /// Makes a private Ethernet address from the device number.
    ///
    /// - `side`: a number that is different for each address of the card.
    fn private_mac(&self, side: u8) -> MacAddress {
        let [high, low] = self.device.to_be_bytes();
        MacAddress([0x02, 0, 0, side, high, low])
    }
}

/// The numbers that tell the operator about the work of a card.
#[derive(Default)]
struct Counters {
    /// The packets that the card did not move.
    lost: AtomicU64,
}

impl Counters {
    /// Counts a packet that the card did not move.
    fn lose(&self) {
        self.lost.fetch_add(1, Ordering::Relaxed);
    }
}

/// The part of a network that gets the data of the host.
struct Exchange {
    layer: Layer,
    /// The addresses of the host, with the prefix lengths of their networks.
    networks: Vec<(IpAddr, u8)>,
    addresses: RwLock<Addresses>,
    /// Each packet has its length and its header before it.
    inbox: Inbox,
    /// The program wants data.
    is_started: AtomicBool,
    counters: Arc<Counters>,
}

impl Exchange {
    /// Gives a packet or a frame to the program, if it is for the program. It returns true if the
    /// program must read the data.
    ///
    /// - `data`: the packet or the frame.
    /// - `can_wait`: the function can wait until the program has space.
    fn deliver(&self, data: &[u8], can_wait: bool) -> bool {
        if !self.is_started.load(Ordering::Acquire) {
            return false;
        }
        if data.len() > LONGEST_PACKET {
            self.counters.lose();
            return false;
        }
        let Some(header) = self.header(data) else { return false };
        let append = |area: &mut Vec<u8>| {
            area.extend(((HEADER + data.len()) as u16).to_be_bytes());
            area.extend(header);
            area.extend_from_slice(data);
        };
        let length = LENGTH + HEADER + data.len();
        let is_added = if can_wait {
            self.inbox.add(length, append)
        } else {
            self.inbox.add_within(length, Duration::ZERO, append)
        };
        if !is_added {
            self.counters.lose();
        }
        is_added
    }

    /// Makes the header for a packet or a frame. The result is `None` if the program does not get
    /// the data.
    ///
    /// - `data`: the packet or the frame.
    fn header(&self, data: &[u8]) -> Option<[u8; HEADER]> {
        let addresses = self.addresses.read().unwrap_or_else(PoisonError::into_inner);
        match self.layer {
            Layer::Ethernet => {
                let to = data.first_chunk::<{ ethernet::HEADER }>()?.first_chunk().copied()?;
                let receivers = addresses.find_ethernet(MacAddress(to))?;
                Some(packet::ethernet_header(receivers, data.len() as u16))
            }
            Layer::Ip => {
                let to = packet::destination(data)?;
                let receivers = addresses.find_ip(to, &self.networks)?;
                Some(packet::ip_header(receivers, to, data))
            }
        }
    }
}

/// The reason why the card does not accept the data in a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IncorrectHeader;

/// A network of the host that is open.
pub struct Network {
    exchange: Arc<Exchange>,
    host: HostNetwork,
    /// The Ethernet address that the card gives to the program.
    mac: MacAddress,
    /// The Ethernet address of all other computers, if the host has none.
    other_mac: MacAddress,
}

/// The size of the header before each packet of the program.
pub const HEADER_SIZE: usize = HEADER;

impl Network {
    /// Opens a network.
    ///
    /// - `config`: the properties of the card.
    /// - `layer`: the type of data.
    /// - `counters`: the numbers for the operator.
    /// - `wake`: tells the device with the data queues that there are data.
    fn open(
        config: &CardConfig,
        layer: Layer,
        counters: &Arc<Counters>,
        wake: &Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        let exchange = Arc::new(Exchange {
            layer,
            networks: config.addresses.clone(),
            addresses: RwLock::default(),
            inbox: Inbox::new(INBOX),
            is_started: AtomicBool::new(false),
            counters: Arc::clone(counters),
        });
        let (receiver, wake) = (Arc::clone(&exchange), Arc::clone(wake));
        let host = HostNetwork::open(&config.host(layer), move |_, data| {
            if receiver.deliver(data, true) {
                wake();
            }
        })?;
        let made = match layer {
            // The host and the program must have different addresses.
            Layer::Ethernet => MacAddress(host.mac()?).next(),
            Layer::Ip => config.private_mac(1),
        };
        let mac = config.mac.unwrap_or(made);
        Ok(Self { exchange, host, mac, other_mac: config.private_mac(2) })
    }

    /// Takes the packets for the program. It does not wait. The result is false if there are
    /// none. Use [`next_packet`] to read them.
    ///
    /// - `packets`: the area for the packets. The function replaces its contents.
    pub fn take(&self, packets: &mut Vec<u8>) -> bool {
        self.exchange.inbox.take(packets, Duration::ZERO)
    }

    /// Examines the header of a packet of the program, and returns the length of the packet.
    ///
    /// - `header`: the header.
    pub fn length(&self, header: &[u8; HEADER_SIZE]) -> Result<usize, IncorrectHeader> {
        match (Output::read(header), self.exchange.layer) {
            (Some((Output::Ethernet, length)), Layer::Ethernet)
            | (Some((Output::Ip { .. }, length)), Layer::Ip) => Ok(length),
            _ => Err(IncorrectHeader),
        }
    }

    /// Sends a packet of the program to the host. If the host does not accept it, it is lost, the
    /// same as on a real network.
    ///
    /// - `header`: the header, which [`Network::length`] accepted.
    /// - `data`: the packet.
    pub fn send(&self, header: &[u8; HEADER_SIZE], data: &[u8]) {
        let output = Output::read(header);
        let Some(data) = output.and_then(|(output, _)| output.contents(data)) else {
            self.exchange.counters.lose();
            return;
        };
        if self.exchange.layer == Layer::Ip
            && let Some(answer) = packet::answer_solicitation(data, self.other_mac)
        {
            // The device with the data queues does this. Thus it does not have to wake up.
            self.exchange.deliver(&answer, false);
            return;
        }
        if !self.exchange.is_started.load(Ordering::Acquire) || self.host.send(data).is_err() {
            self.exchange.counters.lose();
        }
    }

    /// Returns the addresses, to change them.
    fn addresses(&self) -> std::sync::RwLockWriteGuard<'_, Addresses> {
        self.exchange.addresses.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts or stops the network.
    ///
    /// - `is_started`: the program wants data.
    fn start(&self, is_started: bool) {
        self.exchange.is_started.store(is_started, Ordering::Release);
        if !is_started {
            self.exchange.inbox.clear();
        }
    }
}

impl Drop for Network {
    /// Stops the thread that receives the data. It possibly waits for space.
    fn drop(&mut self) {
        self.exchange.inbox.close();
    }
}

/// Divides an area of [`Network::take`] into its first packet and the other ones. The result is
/// `None` if the area is empty. The packet has a header.
///
/// - `packets`: the area.
pub fn next_packet(packets: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = packets.split_first_chunk::<LENGTH>()?;
    rest.split_at_checked(u16::from_be_bytes(*length).into())
}

/// A card. Its three devices use it at the same time.
pub struct OpenSystemsAdapter {
    config: CardConfig,
    protocol: Mutex<Protocol>,
    /// The answers that the program did not read yet.
    answers: Mutex<VecDeque<Vec<u8>>>,
    /// A notification tells that there is an answer.
    has_answer: Condvar,
    port: Port,
}

/// The side of a card with the network.
struct Port {
    config: CardConfig,
    network: Mutex<Option<Arc<Network>>>,
    counters: Arc<Counters>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The last error that occurred when the host had to find the program.
    route_error: Mutex<Option<String>>,
}

/// Locks a part of the card.
///
/// - `part`: the part.
fn lock<T>(part: &Mutex<T>) -> MutexGuard<'_, T> {
    part.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Port {
    /// Returns the network, or `None` if the program did not open it.
    fn network(&self) -> Option<Arc<Network>> {
        lock(&self.network).clone()
    }
}

impl Card for Port {
    fn open(&self, layer: Layer) -> io::Result<u16> {
        let mut current = lock(&self.network);
        match &*current {
            Some(network) if network.exchange.layer == layer && network.host.error().is_none() => {
                network.start(false);
                *network.addresses() = Addresses::default();
            }
            _ => {
                // The new network can have the same name. Thus close the old one first.
                *current = None;
                let network = Network::open(&self.config, layer, &self.counters, &self.wake)?;
                *current = Some(Arc::new(network));
            }
        }
        current.as_ref().expect("the network is open").host.mtu()
    }

    fn start(&self, is_started: bool) {
        if let Some(network) = self.network() {
            network.start(is_started);
        }
    }

    fn mac(&self) -> MacAddress {
        self.network().map_or_else(|| self.config.private_mac(1), |network| network.mac)
    }

    fn add(&self, address: Address) -> Result<(), Refusal> {
        let Some(network) = self.network() else { return Err(Refusal::Full) };
        network.addresses().add(address)?;
        let Address::Ip(IpAddr::V4(ip)) = address else { return Ok(()) };
        let is_near = |&(host, prefix): &(IpAddr, u8)| match host {
            IpAddr::V4(host) => {
                (host.to_bits() ^ ip.to_bits()).leading_zeros() >= u32::from(prefix)
            }
            IpAddr::V6(_) => false,
        };
        let is_known = self.config.is_prepared() || self.config.addresses.iter().any(is_near);
        if network.exchange.layer == Layer::Ethernet || is_known {
            return Ok(());
        }
        network.host.add_route(ip, 32).map_err(|error| {
            network.addresses().remove(address);
            *lock(&self.route_error) = Some(error.to_string());
            Refusal::Host
        })
    }

    fn remove(&self, address: Address) -> bool {
        self.network().is_some_and(|network| network.addresses().remove(address))
    }

    fn accept_all(&self, is_wanted: bool) {
        if let Some(network) = self.network() {
            network.addresses().accepts_all = is_wanted;
        }
    }
}

impl OpenSystemsAdapter {
    /// Makes a card. It does not open the adapter of the host.
    ///
    /// - `config`: the properties.
    /// - `wake`: tells the device with the data queues that there are data.
    pub fn new(config: CardConfig, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let port = Port {
            config: config.clone(),
            network: Mutex::default(),
            counters: Arc::default(),
            wake: Arc::new(wake),
            route_error: Mutex::default(),
        };
        Self {
            config,
            protocol: Mutex::default(),
            answers: Mutex::default(),
            has_answer: Condvar::new(),
            port,
        }
    }

    /// Does a command to write a message. It returns true if the message is an identification.
    /// The program can then read answers from the device.
    ///
    /// - `block`: the message.
    pub fn write(&self, block: &[u8]) -> Result<bool, Problem> {
        let answer = lock(&self.protocol).answer(block, &self.port)?;
        let is_identification = matches!(answer, Answer::Identification(_));
        if let Answer::Identification(answer) | Answer::Message(answer) = answer {
            lock(&self.answers).push_back(answer);
            self.has_answer.notify_all();
        }
        Ok(is_identification)
    }

    /// Waits for an answer. The result is `None` if there is none after a given time.
    ///
    /// - `limit`: the time to wait.
    pub fn read(&self, limit: Duration) -> Option<Vec<u8>> {
        let answers = lock(&self.answers);
        let (mut answers, _) = self
            .has_answer
            .wait_timeout_while(answers, limit, |answers| answers.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        answers.pop_front()
    }

    /// Removes the answers that the program did not read.
    pub fn reset(&self) {
        lock(&self.answers).clear();
    }

    /// Returns the network, or `None` if the program did not open it.
    pub fn network(&self) -> Option<Arc<Network>> {
        self.port.network()
    }

    /// Returns the number of the first device.
    pub fn first_device(&self) -> u16 {
        self.config.device
    }

    /// Describes the card for the operator.
    pub fn describe(&self) -> String {
        let Some(network) = self.network() else { return "not open".to_owned() };
        let layer = if network.exchange.layer == Layer::Ip { 3 } else { 2 };
        let mut text = format!("layer {layer} ({})", network.host.name());
        let lost = self.port.counters.lost.load(Ordering::Relaxed);
        if lost != 0 {
            text += &format!(" lost {lost}");
        }
        for error in
            [network.host.error(), lock(&self.port.route_error).clone()].into_iter().flatten()
        {
            text += &format!(" (error: {error})");
        }
        text
    }
}

#[cfg(test)]
mod tests;
