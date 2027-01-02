// SPDX-License-Identifier: QPL-1.0
// COMM3705.C   (C) Copyright Roger Bowler, 2008-2012
//              (C) Copyright MHP, 2007 (see below)
// comm3705.c - (C) Copyright 2007 by MHP <ikj1234i at yahoo dot com>
// Translated to Rust from comm3705.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The state of the network that a 3705 controller shows to the program.
//!
//! The network has two controllers, which the configuration names. The local one is on the
//! channel. The remote one has one unit with one terminal. The program starts the controllers,
//! the unit and the terminal, and then it connects the terminal to an application.

use std::collections::VecDeque;

use super::unit::{Format, HEADERS, PADDING, SUBAREA_SHIFT, Unit, first, request};

/// The largest number of messages that wait for the program.
const LARGEST_QUEUE: usize = 64;
/// The largest number of inputs of the terminal that wait for the program.
const LARGEST_INPUT: usize = 16;
/// The smallest size of a block that can contain a message with some data.
pub const SMALLEST_BLOCK: usize = 64;
/// The characters at the end of a line: carriage return and line feed.
const LINE_END: [u8; 2] = [0x0D, 0x25];

/// The flags of a complete message.
const NORMAL: [u8; 2] = [0x1C, 0];
/// The flags of a complete message that goes before the other ones.
const EXPEDITED: [u8; 2] = [0x1D, 0];
/// The properties of a request that controls the network.
const CONTROL_REQUEST: [u8; 3] = [0x0B, 0, 0];
/// The properties of a request that interrupts the application.
const SIGNAL_REQUEST: [u8; 3] = [0x4B, 0x80, 0];
/// The bits of the second byte of the properties that tell which response the sender wants.
const RESPONSE_MASK: u8 = 0xF0;
/// The sender wants a response for each message.
const DEFINITE_RESPONSE: u8 = 0x80;
/// The sender wants a response only after an error, and the receiver tells its speed.
const EXCEPTION_RESPONSE: u8 = 0x90;
/// The bit of the third byte of the properties that lets the application send.
const CHANGE_DIRECTION: u8 = 0x20;

/// A controller of the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    /// The number of the subarea, from 1 to 31.
    pub subarea: u8,
    /// The name of its control program, in the character set of the guest.
    pub name: [u8; 8],
}

impl Node {
    /// Returns true if an address is in the subarea of the controller.
    ///
    /// - `address`: the address.
    fn has(&self, address: u16) -> bool {
        address >> 8 == (u16::from(self.subarea) << SUBAREA_SHIFT) >> 8
    }
}

/// The properties of the network in the configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The local and the remote controller.
    pub nodes: [Node; 2],
    /// The identification of the unit: 12 bits for its type, and 20 bits for its number.
    pub identification: u32,
    /// The size of the blocks that the program reads.
    pub block: usize,
    /// The format of the addresses.
    pub format: Format,
}

/// What the terminal must do after a message of the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Show data.
    Show {
        /// The data.
        data: Vec<u8>,
        /// These are the last data of a chain.
        is_last: bool,
    },
    /// The unit got this address. The person can use the terminal.
    Welcome(u16),
    /// The program ended the connection.
    HangUp,
}

/// Input of the terminal that waits for the program.
#[derive(Debug)]
struct Input {
    data: Vec<u8>,
    /// The number of bytes that the program already got.
    done: usize,
}

/// The state of the network.
#[derive(Debug)]
pub struct Network {
    options: Options,
    /// The numbers of the last messages of the two controllers.
    sequences: [u16; 2],
    /// The address of the controller that the program started last.
    controller: u16,
    /// The address of the control point in the program.
    control_point: u16,
    /// The address of the unit.
    unit: u16,
    /// The address of the terminal. It is `None` if the program did not start the terminal.
    terminal: Option<u16>,
    /// The application, if the terminal is in a session.
    application: Option<u16>,
    /// The number of the last message of the terminal.
    sequence: u16,
    /// Is true if a person is connected, and if this person has a display.
    person: Option<bool>,
    /// The person connected before the program started the controllers.
    must_call: bool,
    /// The program did not complete the end of the last connection.
    is_ending: bool,
    /// The messages for the program.
    queue: VecDeque<Unit>,
    input: VecDeque<Input>,
}

impl Network {
    /// Makes a network that the program did not start yet.
    ///
    /// - `options`: the properties.
    pub fn new(options: Options) -> Self {
        Self {
            options,
            sequences: [0; 2],
            controller: 0,
            control_point: 0,
            unit: 0,
            terminal: None,
            application: None,
            sequence: 0,
            person: None,
            must_call: false,
            is_ending: false,
            queue: VecDeque::new(),
            input: VecDeque::new(),
        }
    }

    /// Returns true if the program can read a message.
    pub fn has_message(&self) -> bool {
        !self.queue.is_empty() || !self.input.is_empty()
    }

    /// Returns true if the program did not complete the end of the last connection. It possibly
    /// rejects a unit that calls now.
    pub fn is_ending(&self) -> bool {
        self.is_ending
    }

    /// Adds a message for the program. If the program does not read its messages, the network
    /// loses the new ones.
    ///
    /// - `unit`: the message.
    fn send(&mut self, unit: Unit) {
        if self.queue.len() < LARGEST_QUEUE {
            self.queue.push_back(unit);
        }
    }

    /// Returns the number for a new message of a controller. It is zero for other addresses.
    ///
    /// - `origin`: the address of the controller.
    fn next_sequence(&mut self, origin: u16) -> u16 {
        let index = self.options.nodes.iter().position(|node| node.has(origin));
        index.map_or(0, |index| {
            self.sequences[index] = self.sequences[index].wrapping_add(1);
            self.sequences[index]
        })
    }

    /// Sends a request of the last controller to the control point.
    ///
    /// - `code`: the code of the request.
    /// - `data`: the other bytes of the request.
    fn send_control(&mut self, code: [u8; 3], data: &[u8]) {
        let unit = Unit {
            flags: NORMAL,
            destination: self.control_point,
            origin: self.controller,
            sequence: self.next_sequence(self.controller),
            properties: CONTROL_REQUEST,
            request: [&code, data].concat(),
        };
        self.send(unit);
    }

    /// Connects a person to the terminal. The unit then calls the program.
    ///
    /// - `is_display`: the person has a 3270 display, and not a typewriter.
    pub fn connect(&mut self, is_display: bool) {
        self.person = Some(is_display);
        match (self.options.format, self.controller) {
            (Format::Complete, 0) => self.must_call = true,
            (Format::Complete, _) => self.call(is_display),
            // The program always knows a local controller.
            (Format::Local(_), _) => {}
        }
    }

    /// Calls the program.
    ///
    /// - `is_display`: the person has a 3270 display, and not a typewriter.
    fn call(&mut self, is_display: bool) {
        self.must_call = false;
        // The address of the line in the remote controller, and the type of the unit.
        let line = [self.options.nodes[1].subarea << (SUBAREA_SHIFT - 8), 1];
        let data = [line, [if is_display { 2 } else { 1 }, 0]].concat();
        let identification = self.options.identification.to_be_bytes();
        self.send_control(request::REQUEST_CONTACT, &[&data[..], &identification].concat());
    }

    /// Ends the connection of the person. The program gets a message, if it did not end the
    /// connection itself.
    pub fn disconnect(&mut self) {
        self.input.clear();
        if self.person.take().is_some()
            && self.options.format == Format::Complete
            && self.controller != 0
        {
            let [high, low] = self.unit.to_be_bytes();
            self.send_control(request::INOPERATIVE, &[high, low, 1]);
            self.is_ending = true;
        }
    }

    /// Gets input of the person. The network ignores it if the program did not start the
    /// terminal.
    ///
    /// - `data`: the data of a display, or a line without its end.
    pub fn enter(&mut self, mut data: Vec<u8>) {
        if self.terminal.is_none() || self.input.len() >= LARGEST_INPUT {
            return;
        }
        // An application gets the complete line, but the control point only its text.
        if self.person == Some(false) && self.application.is_some() {
            data.extend(LINE_END);
        }
        self.input.push_back(Input { data, done: 0 });
    }

    /// Interrupts the application.
    pub fn interrupt(&mut self) {
        if let (Some(origin), Some(destination)) = (self.terminal, self.application) {
            self.send(Unit {
                flags: EXPEDITED,
                destination,
                origin,
                // Messages that go before the other ones have numbers of their own.
                sequence: 0x1111,
                properties: SIGNAL_REQUEST,
                request: vec![request::SIGNAL, 0, 1],
            });
        }
    }

    /// Returns the next message for the program, and removes it.
    pub fn take_message(&mut self) -> Option<Unit> {
        self.queue.pop_front().or_else(|| self.next_input())
    }

    /// Makes a message with input of the person. Input that is too long for one message becomes
    /// a chain.
    fn next_input(&mut self) -> Option<Unit> {
        let origin = self.terminal?;
        let input = self.input.front_mut()?;
        let largest = self.options.block.saturating_sub(PADDING + HEADERS).max(1);
        let (start, end) = (input.done, input.data.len().min(input.done + largest));
        let request = input.data[start..end].to_vec();
        input.done = end;
        let is_last = end == input.data.len();
        if is_last {
            self.input.pop_front();
        }
        self.sequence = self.sequence.wrapping_add(1);
        let chain = if start == 0 { first::BEGINS_CHAIN } else { 0 }
            | if is_last { first::ENDS_CHAIN } else { 0 };
        let (destination, response, direction) = match self.application {
            Some(application) if is_last => (application, EXCEPTION_RESPONSE, CHANGE_DIRECTION),
            Some(application) => (application, EXCEPTION_RESPONSE, 0),
            None => (self.control_point, DEFINITE_RESPONSE, 0),
        };
        Some(Unit {
            flags: NORMAL,
            destination,
            origin,
            sequence: self.sequence,
            properties: [chain, response, direction],
            request,
        })
    }

    /// Does a message of the program.
    ///
    /// - `unit`: the message.
    pub fn receive(&mut self, unit: &Unit) -> Option<Action> {
        if !unit.is_request() {
            return None;
        }
        let mut action = None;
        let is_data = unit.properties[0] & first::NOT_DATA == 0;
        if is_data && self.person.is_some() && self.terminal == Some(unit.destination) {
            let is_last = unit.properties[0] & first::ENDS_CHAIN != 0;
            action = Some(Action::Show { data: unit.request.clone(), is_last });
        }
        if unit.properties[1] & RESPONSE_MASK == DEFINITE_RESPONSE {
            let request = self.answer(unit);
            let [p0, p1, _] = unit.properties;
            self.send(Unit {
                destination: unit.origin,
                origin: unit.destination,
                properties: [p0 | first::RESPONSE | first::BEGINS_CHAIN | first::ENDS_CHAIN, p1, 0],
                request,
                ..*unit
            });
            action = action.or_else(|| self.change(unit));
        }
        let command = unit.command();
        if command.starts_with(&request::CONTACT) {
            // The unit is always ready.
            let sequence = self.next_sequence(unit.destination);
            let address = command.get(3..5).unwrap_or(&[0, 0]);
            self.send(Unit {
                flags: NORMAL,
                destination: unit.origin,
                origin: unit.destination,
                sequence,
                properties: [unit.properties[0], 0, unit.properties[2]],
                request: [&request::CONTACTED, address, &[1]].concat(),
            });
        }
        action
    }

    /// Returns the data of the response to a request. They start with the code of the request.
    ///
    /// - `unit`: the request.
    fn answer(&self, unit: &Unit) -> Vec<u8> {
        let command = unit.command();
        match command {
            [request::ACTIVATE_UNIT, 2, ..] => {
                let node = self.options.nodes.iter().find(|node| node.has(unit.destination));
                let name = node.map_or(&[][..], |node| &node.name);
                [&[request::ACTIVATE_UNIT, 2], name].concat()
            }
            [request::ACTIVATE_UNIT, 1, ..] => vec![request::ACTIVATE_UNIT, 1],
            [request::NETWORK, ..] => command[..command.len().min(3)].to_vec(),
            _ => command[..command.len().min(1)].to_vec(),
        }
    }

    /// Changes the state of the network for a request that controls it.
    ///
    /// - `unit`: the request.
    fn change(&mut self, unit: &Unit) -> Option<Action> {
        match *unit.command() {
            [request::ACTIVATE_UNIT, 2, ..] => {
                self.controller = unit.destination;
                self.is_ending = false;
                self.control_point = unit.origin;
                let index = self.options.nodes.iter().position(|node| node.has(unit.destination));
                if let Some(index) = index {
                    self.sequences[index] = 0;
                }
            }
            [request::ACTIVATE_UNIT, 1, ..] => self.unit = unit.destination,
            [request::ACTIVATE_TERMINAL, ..] => {
                self.terminal = Some(unit.destination);
                self.control_point = unit.origin;
                self.application = None;
            }
            [request::BIND, ..] => {
                self.application = Some(unit.origin);
                self.sequence = 0;
            }
            // The program immediately starts a different session if the second byte is 2.
            [request::UNBIND, 2, ..] => {}
            [request::UNBIND, ..] => self.application = None,
            [request::DEACTIVATE_TERMINAL, ..] => {
                self.is_ending |= self.person.is_some();
                return self.hang_up();
            }
            [request::NETWORK, a, b, ..] => match [request::NETWORK, a, b] {
                request::ASSIGN_ADDRESS => {
                    let address = unit.request.get(7..9)?;
                    return Some(Action::Welcome(u16::from_be_bytes([address[0], address[1]])));
                }
                request::ABANDON => {
                    self.is_ending = false;
                    return self.hang_up();
                }
                request::ACCEPT_CALLS if self.must_call => {
                    if let Some(is_display) = self.person {
                        self.call(is_display);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        None
    }

    /// Ends the connection of the person without a message for the program.
    fn hang_up(&mut self) -> Option<Action> {
        self.input.clear();
        self.terminal = None;
        self.application = None;
        self.person.take().map(|_| Action::HangUp)
    }
}

#[cfg(test)]
mod tests;
