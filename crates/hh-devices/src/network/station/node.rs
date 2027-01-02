// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// CTCADPT.H    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Willem Konynenberg, 2000-2009
//              (C) Copyright Vic Cross, 2001-2009
//              (C) Copyright David B. Trout, 2002-2009
// Translated to Rust from ctc_lcs.c and ctcadpt.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The mode for Systems Network Architecture, which VTAM uses for an external communication
//! adapter (XCA).
//!
//! The program opens connections to other computers, and the adapter operates their data links.
//! A message between the program and the adapter has two parts. The first part starts with the two
//! lengths, the function, and a token that identifies the connection. The second part starts with
//! a sequence number.
//!
//! IBM did not publish the format. This module has the parts that the programmers of Hyperion
//! found.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use super::llc::{Control, Llc, SNA, code};
use super::{COMMAND, END, HEADER, LONGEST_BLOCK, WriteError, append, frame_at};
use crate::network::Inbox;
use crate::network::ethernet::MacAddress;

/// The answer that accepts a command of a different computer.
const ACCEPTS: Llc = Llc {
    to: SNA,
    from: SNA,
    is_response: true,
    is_poll: true,
    control: Control::Unnumbered(code::ACCEPT),
};
/// The type of a message about a connection.
const MESSAGE: u8 = 4;
/// The length of the control data before the messages in a block.
const CONTROL: usize = 8;
/// The bit in the control data that the program expects from the adapter.
const CONTROL_STATE: u8 = 0x08;
/// The largest number of data bytes in one message.
const LONGEST_DATA: usize = 1493;
/// The same number in a message.
const DATA_LENGTH: [u8; 2] = (LONGEST_DATA as u16).to_be_bytes();
/// The space that the data of other computers cannot use. It is for the answers to the program.
const RESERVE: usize = 0x1000;
/// The token that identifies the adapter, and not one connection.
const ADAPTER: Token = [0, 0, 0, 1];

/// The identification of a connection.
type Token = [u8; 4];

/// The result of a function that sends a frame to the host.
type Sent = Result<(), WriteError>;

/// The codes of the commands.
mod command {
    pub(super) const START: u8 = 0x41;
    pub(super) const STOP: u8 = 0x42;
    pub(super) const STATISTICS: u8 = 0x44;
}

/// The first command of a channel program. It selects the format of the blocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Start {
    /// The channel program has only one command. The blocks have no control data.
    #[default]
    Single,
    /// `CONTROL`. The program writes a block, and reads only control data.
    Control,
    /// `SENSE COMMAND BYTE`. The program writes a block, and then reads control data and messages.
    Sense,
}

/// Returns the next token for a connection. All adapters use different tokens.
fn next_token() -> Token {
    static NEXT: AtomicU32 = AtomicU32::new(0x4000_0240);
    NEXT.fetch_add(0x100, Ordering::Relaxed).to_be_bytes()
}

/// A connection to a different computer.
struct Peer {
    mac: MacAddress,
    /// The program identifies the connection with this token in messages from the adapter.
    inbound: Token,
    /// The adapter identifies the connection with this token in messages from the program.
    outbound: Token,
    /// The other computer started the connection.
    is_caller: bool,
    /// The number of messages before the connection starts.
    exchanges: u16,
    /// The number of messages with data.
    messages: u16,
    /// The number of the next frame with data to the other computer.
    next: u8,
    /// The number of the next frame with data from the other computer.
    expected: u8,
}

impl Peer {
    /// Makes a connection.
    ///
    /// - `mac`: the address of the other computer.
    /// - `is_caller`: the other computer started the connection.
    fn new(mac: MacAddress, is_caller: bool) -> Self {
        Self {
            mac,
            inbound: [0; 4],
            outbound: [0; 4],
            is_caller,
            exchanges: 0,
            messages: 0,
            next: 0,
            expected: 0,
        }
    }

    /// Returns the number of a frame, and increments the counter.
    ///
    /// - `counter`: the counter, with 7 bits.
    fn count(counter: &mut u8) -> u8 {
        let number = *counter;
        *counter = (number + 1) & 0x7F;
        number
    }

    /// Starts the sequence numbers again.
    fn restart(&mut self) {
        (self.next, self.expected) = (0, 0);
    }
}

/// The state of an adapter in this mode.
#[derive(Default)]
struct State {
    /// The connections. The newest one is the first one.
    peers: VecDeque<Peer>,
    /// The number of identifications that other computers sent.
    identifications: u16,
    /// The program started the network, and read the address of the adapter.
    receives: bool,
}

impl State {
    /// Finds a connection.
    ///
    /// - `is_correct`: returns true for the connection.
    fn find(&mut self, is_correct: impl Fn(&Peer) -> bool) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|peer| is_correct(peer))
    }

    /// Finds the connection to a computer.
    ///
    /// - `mac`: the address of the computer.
    fn peer(&mut self, mac: MacAddress) -> Option<&mut Peer> {
        self.find(|peer| peer.mac == mac)
    }

    /// Adds a connection. It replaces a connection to the same computer.
    ///
    /// - `peer`: the connection.
    fn add(&mut self, peer: Peer) -> &mut Peer {
        self.peers.retain(|other| other.mac != peer.mac);
        self.peers.push_front(peer);
        &mut self.peers[0]
    }

    /// Removes the connection that has a token, and returns it.
    ///
    /// - `is_correct`: returns true for the connection.
    fn remove(&mut self, is_correct: impl Fn(&Peer) -> bool) -> Option<Peer> {
        let index = self.peers.iter().position(is_correct)?;
        self.peers.remove(index)
    }

    /// Does the function of a frame from a different computer. A frame for a connection that does
    /// not exist has no effect.
    ///
    /// - `header`: the header for the data link.
    /// - `from`: the address of the computer.
    /// - `frame`: the complete frame.
    /// - `data`: the information in the frame.
    /// - `has_space`: the program can get more data.
    fn receive(
        &mut self,
        header: Llc,
        from: MacAddress,
        frame: &[u8],
        data: &[u8],
        has_space: bool,
    ) -> Reaction {
        /// The start of the second part of a message before the connection starts. The program gets
        /// the addresses and the first bytes of the frame after it.
        const START: [u8; 9] = [0xC0, 0, 0, 0, 0, 0, 0, 0, 0];
        /// The end of the first part of such a message.
        const FIRST: &[&[u8]] = &[&ADAPTER, &[0]];
        let addresses = &frame[..12];
        let services = &frame[14..17];
        let answer = |control| Reaction { answer: Some(control), message: None };
        let tell = |message| Reaction { answer: None, message: Some(message) };
        let code = match header.control {
            Control::Data { number, .. } => {
                let Some(peer) = self.peer(from) else { return Reaction::default() };
                // Without space, the other computer gets no answer. It sends the data again.
                if number == peer.expected && !has_space {
                    return Reaction::default();
                }
                let mut message = None;
                if number == peer.expected {
                    Peer::count(&mut peer.expected);
                    peer.messages = peer.messages.wrapping_add(1);
                    let first = [&peer.inbound[..], &[1, 0, 0, 0x40, 0, 0, 0xFF, 0]];
                    let second = [&[0, 0], &frame[..4], data];
                    message = Some(self::message(0x4D10, 0x6001, &first, peer.messages, &second));
                }
                return Reaction { message, ..answer(Control::Ready { expected: peer.expected }) };
            }
            Control::Ready { .. } | Control::Flow => {
                let expected = self.peer(from).map(|peer| peer.expected);
                let expected = expected.filter(|_| header.is_poll && !header.is_response);
                return expected.map_or_else(Reaction::default, |expected| {
                    answer(Control::Ready { expected })
                });
            }
            Control::Unnumbered(code) => code,
        };
        if code == code::TEST && !header.is_response {
            return answer(header.control);
        }
        // A computer can start a connection that the program does not know.
        if code == code::IDENTIFY && !header.is_response {
            match self.peer(from) {
                Some(peer) => peer.is_caller = true,
                None if data.is_empty() => {
                    self.add(Peer::new(from, true));
                }
                None => return Reaction::default(),
            }
            self.identifications = self.identifications.wrapping_add(1);
            let mut start = START;
            (start[4], start[5]) = (4, 8);
            let second = [&start, addresses, services, data];
            return tell(message(0x4C22, 0x6003, FIRST, self.identifications, &second));
        }
        let Some(peer) = self.peer(from) else { return Reaction::default() };
        let inbound = &peer.inbound[..];
        match code {
            code::TEST | code::IDENTIFY => {
                peer.exchanges = peer.exchanges.wrapping_add(1);
                let mut start = START;
                let (kind, end) = if code == code::TEST {
                    (0x4C25, &[4][..])
                } else {
                    (start[4], start[5]) = (8, 8);
                    (0x4C22, data)
                };
                let second = [&start, addresses, services, end];
                tell(message(kind, 0x6003, FIRST, peer.exchanges, &second))
            }
            code::CONNECT => {
                let first = [inbound];
                tell(message(0x4D00, 0x6001, &first, peer.messages, &[&peer.outbound, &[0]]))
            }
            code::ACCEPT => {
                let number = peer.messages;
                peer.messages = number.wrapping_add(1);
                let first = [&peer.inbound[..], &tail(USUAL_STATE)];
                tell(message(0xCD00, 0x6001, &first, number, &[]))
            }
            code::DISCONNECT => {
                let first = [inbound, &tail(0x7656)];
                tell(message(0x4C0B, 0x6001, &first, 0x4000, &[]))
            }
            _ => Reaction::default(),
        }
    }
}

/// The effect of a frame from a different computer.
#[derive(Default)]
struct Reaction {
    /// The answer to the other computer.
    answer: Option<Control>,
    /// A message for the program.
    message: Option<Vec<u8>>,
}

/// A message from the program.
struct Request<'a> {
    kind: u16,
    /// The first part, with its length and the type.
    first: &'a [u8],
    second: &'a [u8],
}

impl<'a> Request<'a> {
    /// Examines a message. The result is `None` if it is too short.
    ///
    /// - `data`: the message, without the header that each frame has in a block.
    fn new(data: &'a [u8]) -> Option<Self> {
        let number = |at| Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?));
        let (first, rest) = data.split_at_checked(number(0)?.into())?;
        Some(Self { kind: number(2)?, first, second: rest.get(..number(4)?.into())? })
    }

    /// Returns some bytes of the first part.
    ///
    /// - `at`: the position.
    fn token(&self, at: usize) -> Option<Token> {
        self.first.get(at..)?.first_chunk().copied()
    }

    /// Returns an address in the second part.
    ///
    /// - `at`: the position.
    fn mac(&self, at: usize) -> Option<MacAddress> {
        self.second.get(at..)?.first_chunk().copied().map(MacAddress)
    }

    /// Returns the sequence number.
    fn number(&self) -> Option<u16> {
        self.second.get(1..)?.first_chunk().copied().map(u16::from_be_bytes)
    }
}

/// Makes a message for the program, without the header that each frame has in a block.
///
/// - `kind`: the type of the message.
/// - `flags`: two bytes whose function is not known.
/// - `first`: the other fields of the first part.
/// - `number`: the sequence number.
/// - `second`: the other fields of the second part.
fn message(kind: u16, flags: u16, first: &[&[u8]], number: u16, second: &[&[u8]]) -> Vec<u8> {
    /// The length of the lengths, the type and the flags.
    const START: usize = 8;
    /// The length of the first byte and the sequence number.
    const NUMBER: usize = 3;
    let (first, second) = (first.concat(), second.concat());
    let lengths = [(START + first.len()) as u16, (NUMBER + second.len()) as u16];
    let start = [lengths[0], kind, lengths[1], flags].map(u16::to_be_bytes);
    let mut message = [start.as_flattened(), &first, &[1], &number.to_be_bytes(), &second].concat();
    // The next frame in the block starts at an even address.
    message.resize(message.len().next_multiple_of(2), 0);
    message
}

/// Makes the end of the first part, which many messages have.
///
/// - `state`: two bytes that are different for some messages.
fn tail(state: u16) -> [u8; 12] {
    let [high, low] = state.to_be_bytes();
    [0, 0, 0, 0, 0, 0, high, low, 0, 0, 0, 0]
}

/// The state that most messages have.
const USUAL_STATE: u16 = 0x7000;

/// A function that tells the device that there are messages for the program.
type Wake = Box<dyn Fn() + Send + Sync>;

/// A connection of the program to the network, in this mode.
pub(super) struct Node {
    port: u8,
    state: Mutex<State>,
    /// The messages that the program did not read.
    inbox: Arc<Inbox>,
    wake: OnceLock<Wake>,
}

impl Node {
    /// Makes a connection that the program does not use yet.
    ///
    /// - `port`: the port.
    pub(super) fn new(port: usize) -> Self {
        Self {
            port: port as u8,
            state: Mutex::default(),
            inbox: Arc::new(Inbox::new(LONGEST_BLOCK - CONTROL - END)),
            wake: OnceLock::new(),
        }
    }

    /// Locks the state.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the area with the messages that the program did not read.
    pub(super) fn inbox(&self) -> &Arc<Inbox> {
        &self.inbox
    }

    /// Returns true if the program wants frames.
    pub(super) fn receives(&self) -> bool {
        self.state().receives
    }

    /// Selects the function that the adapter calls if a different computer sends data.
    ///
    /// - `wake`: the function. Only the first one has an effect.
    pub(super) fn on_data(&self, wake: Wake) {
        let _ = self.wake.set(wake);
    }

    /// Returns to the initial state.
    pub(super) fn reset(&self) {
        *self.state() = State::default();
        self.inbox.clear();
    }

    /// Adds a frame for the program. It is lost if the program did not read for a long time.
    ///
    /// - `kind`: the type of the frame.
    /// - `data`: the frame.
    fn put(&self, kind: u8, data: &[u8]) {
        let port = if kind == COMMAND { self.port } else { 0 };
        let add = |block: &mut Vec<u8>| append(block, kind, port, data);
        self.inbox.add_within(HEADER + data.len(), Duration::ZERO, add);
    }

    /// Gets a block for the program. It does not wait.
    ///
    /// - `start`: the first command of the channel program.
    /// - `block`: the area for the block. The function replaces its contents.
    pub(super) fn read(&self, start: Start, block: &mut Vec<u8>) {
        block.clear();
        if start != Start::Control && self.inbox.take(block, Duration::ZERO) {
            block.extend([0; END]);
        }
        if start != Start::Single {
            let [high, low] = (block.len() as u16).to_be_bytes();
            let control: [u8; CONTROL] = [high, low, CONTROL_STATE, 0, 0, 0, 0, 0];
            block.splice(..0, control);
        }
    }

    /// Does a command to write.
    ///
    /// - `start`: the first command of the channel program.
    /// - `block`: the block.
    /// - `mac`: the address of the program.
    /// - `send`: sends a frame to the host.
    pub(super) fn write(
        &self,
        start: Start,
        block: &[u8],
        mac: MacAddress,
        send: &dyn Fn(&[u8]) -> io::Result<()>,
    ) -> Result<(), WriteError> {
        let skip = if start == Start::Single { 0 } else { CONTROL };
        let Some(block) = block.get(skip..) else { return Ok(()) };
        let mut at = 0;
        while let Some(frame) = frame_at(block, at)? {
            let data = &block[at + HEADER..frame.next];
            match frame.kind {
                COMMAND => self.command(data, mac).ok_or(WriteError::Block(at))?,
                MESSAGE => {
                    let request = Request::new(data).ok_or(WriteError::Block(at))?;
                    self.request(&request, mac, send).ok_or(WriteError::Block(at))??;
                }
                other => return Err(WriteError::Type(other)),
            }
            at = frame.next;
        }
        Ok(())
    }

    /// Does a command, and sends the reply. The result is `None` if the command is too short.
    ///
    /// - `data`: the command, without the header of the frame.
    /// - `mac`: the address of the program.
    fn command(&self, data: &[u8], mac: MacAddress) -> Option<()> {
        /// The initiator of a command for Systems Network Architecture.
        const INITIATOR: u8 = 0x80;
        let &[code, _, high, low, ..] = data else { return None };
        // A short command gets a reply with the usual length.
        let mut reply = data.to_vec();
        let length = match code {
            command::START => 20,
            command::STATISTICS => 22,
            _ => 16,
        };
        reply.resize(length, 0);
        reply[..4].copy_from_slice(&[code, INITIATOR, high, low]);
        reply[4..6].fill(0);
        reply[7] = self.port;
        match code {
            command::START => {
                reply[8..10].copy_from_slice(&0x0200_u16.to_be_bytes());
                // This is the length of the longest block that the program reads.
                reply[16..20].copy_from_slice(&(LONGEST_BLOCK as u32).to_be_bytes());
            }
            command::STATISTICS => {
                // The adapter has one address, and it is an Ethernet address.
                reply[8..12].copy_from_slice(&[1, 4, 0, 1]);
                reply[14] = 6;
                reply[15..21].copy_from_slice(&mac.0);
                self.state().receives = true;
            }
            // Old messages are not for the program after this command.
            command::STOP => self.reset(),
            _ => reply[4..6].fill(0xFF),
        }
        self.put(COMMAND, &reply);
        Some(())
    }

    /// Does the function of a message from the program. The result is `None` if the message is
    /// too short. A message for a connection that does not exist has no effect.
    ///
    /// - `request`: the message.
    /// - `mac`: the address of the program.
    /// - `send`: sends a frame to the host.
    fn request(
        &self,
        request: &Request<'_>,
        mac: MacAddress,
        send: &dyn Fn(&[u8]) -> io::Result<()>,
    ) -> Option<Sent> {
        let mut state = self.state();
        let send = |frame: &[u8]| super::transmit(send, frame);
        let number = request.number();
        match request.kind {
            // Data for the other computer.
            0x0D10 => {
                let token = request.token(8)?;
                let data = request.second.get(5..)?;
                let Some(peer) = state.find(|peer| peer.outbound == token) else {
                    return Some(Ok(()));
                };
                if data.len() > LONGEST_DATA {
                    return None;
                }
                let control =
                    Control::Data { number: Peer::count(&mut peer.next), expected: peer.expected };
                let header = Llc { is_poll: false, ..Llc::command(control) };
                return Some(send(&header.frame(peer.mac, mac, data)));
            }
            // The program starts a data link, or accepts that the other computer starts it.
            0x0D00 | 0x8D00 => {
                let (token, number) = (request.token(8)?, number?);
                let Some(peer) = state.find(|peer| peer.outbound == token) else {
                    return Some(Ok(()));
                };
                peer.restart();
                let header = if request.kind == 0x0D00 {
                    peer.messages = number;
                    Llc::command(Control::Unnumbered(code::CONNECT))
                } else {
                    ACCEPTS
                };
                return Some(send(&header.frame(peer.mac, mac, &[])));
            }
            // The program accepts that the other computer ended the data link.
            0x8C0B => {
                let token = request.token(8)?;
                if let Some(peer) = state.remove(|peer| peer.outbound == token) {
                    return Some(send(&ACCEPTS.frame(peer.mac, mac, &[])));
                }
            }
            // The program opens a connection.
            0x0C0A => {
                let (other, inbound) = (request.mac(3)?, request.token(12)?);
                let peer = match state.peers.iter().position(|peer| peer.mac == other) {
                    // The other computer already started the connection.
                    Some(index) if state.peers[index].is_caller => &mut state.peers[index],
                    _ => state.add(Peer::new(other, false)),
                };
                (peer.inbound, peer.outbound) = (inbound, next_token());
                let first = [&peer.inbound, &tail(USUAL_STATE)[..], &peer.outbound];
                self.put(MESSAGE, &message(0xCC0A, 0x6001, &first, number?, &[]));
            }
            // The program closes a connection.
            0x0C0B => {
                let peer = match request.first.get(7)? {
                    2 => {
                        let token = request.token(8)?;
                        state.remove(|peer| peer.outbound == token)
                    }
                    4 => {
                        let token = request.token(12)?;
                        state.remove(|peer| peer.inbound == token)
                    }
                    _ => None,
                };
                if let Some(peer) = peer {
                    let first = [&peer.inbound[..], &tail(USUAL_STATE)];
                    self.put(MESSAGE, &message(0xCC0B, 0x6001, &first, number?, &[]));
                }
            }
            // The program looks for a computer, or sends its identification.
            0x0C25 | 0x0C22 => {
                let (to, from) = (request.mac(11)?, request.mac(17)?);
                let &[to_service, from_service] = request.second.get(23..)?.first_chunk()?;
                let Some(peer) = state.peer(to) else { return Some(Ok(())) };
                let is_test = request.kind == 0x0C25;
                let code = if is_test { code::TEST } else { code::IDENTIFY };
                let header = Llc {
                    to: to_service,
                    from: from_service,
                    is_response: !is_test && peer.is_caller,
                    ..Llc::command(Control::Unnumbered(code))
                };
                let data = request.second.get(26..).filter(|_| !is_test).unwrap_or_default();
                if data.len() > LONGEST_DATA {
                    return None;
                }
                return Some(send(&header.frame(to, from, data)));
            }
            // The program starts or stops the adapter. These functions are not known completely.
            0x0C99 => {
                let first = [&[0; 4][..], &tail(0x201E)];
                let second = [&[0, 0, 3, 0, 0, 6][..], &mac.0, &[0, 0], &DATA_LENGTH, &[0, 0]];
                self.put(MESSAGE, &message(0xCC99, 0xC000, &first, number?, &second));
            }
            0x0C0D => {
                // The program later uses this number in messages without a connection.
                let first = [&ADAPTER[..], &tail(USUAL_STATE), &[0x40, 0, 0, 0xDC], &[0; 16]];
                self.put(MESSAGE, &message(0xCC0D, 0x6003, &first, number?, &[&[0; 4]]));
            }
            0x0C0E => {
                let first = [&ADAPTER[..], &tail(USUAL_STATE)];
                self.put(MESSAGE, &message(0xCC0E, 0x6003, &first, number?, &[]));
            }
            0x0C98 => {
                let first = [&[0; 4][..], &tail(USUAL_STATE)];
                self.put(MESSAGE, &message(0xCC98, 0xC000, &first, number?, &[]));
            }
            _ => {}
        }
        Some(Ok(()))
    }

    /// Does the function of a frame from a different computer. It possibly calls the function of
    /// [`Node::on_data`].
    ///
    /// - `frame`: the frame, which is for the program.
    /// - `mac`: the address of the program.
    /// - `send`: sends a frame to the host.
    pub(super) fn receive(
        &self,
        frame: &[u8],
        mac: MacAddress,
        send: &dyn Fn(&[u8]) -> io::Result<()>,
    ) {
        let Some((header, data)) = Llc::read(frame) else { return };
        let Some(&from) = frame[6..].first_chunk() else { return };
        let from = MacAddress(from);
        let mut state = self.state();
        let has_space = self.inbox.has_space(HEADER + data.len() + RESERVE);
        let Reaction { answer, message } = state.receive(header, from, frame, data, has_space);
        if let Some(message) = &message {
            self.put(MESSAGE, message);
        }
        if let Some(answer) = answer {
            // If the host does not accept the frame, the other computer repeats its command.
            let _ = send(&header.answer(answer).frame(from, mac, &[]));
        }
        drop(state);
        if message.is_some()
            && let Some(wake) = self.wake.get()
        {
            wake();
        }
    }
}

#[cfg(test)]
mod tests;
