// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// QETH.H       (C) Copyright Jan Jaeger,   2010-2012
// Translated to Rust from qeth.c and qeth.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands for the network, such as the command that registers an address.
//!
//! The program gets its command back, with a return code and with the functions that the card
//! has. Many commands also change the length.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::addresses::{Address, Refusal};
use super::message::{bytes, half, store, word};
use super::{Card, Problem};
use crate::network::ethernet::MacAddress;

/// The position of the data of a command. The header is before the data.
const DATA: usize = 0x14;
/// The size of the shortest header. It does not have the functions that are in use.
const SHORT_HEADER: usize = 0x10;
/// The position of the return code.
const RETURN_CODE: usize = 0x04;
/// The position of the functions that the card has.
const SUPPORTED: usize = 0x0C;
/// The position of the functions that the program uses.
const ENABLED: usize = 0x10;

/// The functions of the card, as the bits of a number.
mod function {
    pub(super) const ADDRESS_RESOLUTION: u32 = 0x0001;
    pub(super) const FILTER: u32 = 0x0010;
    pub(super) const IPV6: u32 = 0x0020;
    pub(super) const MULTICAST: u32 = 0x0040;
    pub(super) const RESOLUTION_COUNTERS: u32 = 0x0100;
    pub(super) const ADAPTER_PARAMETERS: u32 = 0x0400;
    pub(super) const PASS_THROUGH: u32 = 0x1000;
    /// All functions for IPv6.
    pub(super) const ALL_IPV6: u32 = IPV6 | MULTICAST | ADAPTER_PARAMETERS | PASS_THROUGH;
    /// All functions for IPv4, and for commands that have no protocol.
    pub(super) const ALL_IPV4: u32 = ALL_IPV6 | ADDRESS_RESOLUTION | FILTER | RESOLUTION_COUNTERS;
}

/// The return codes.
mod result {
    pub(super) const CORRECT: u16 = 0x0000;
    pub(super) const NOT_SUPPORTED: u16 = 0x0001;
    pub(super) const INCORRECT_FORMAT: u16 = 0x0006;
    pub(super) const UNKNOWN_IP: u16 = 0x0011;
    pub(super) const INCORRECT_VERSION: u16 = 0x0020;
    pub(super) const KNOWN_ETHERNET: u16 = 0x2005;
    pub(super) const FULL_ETHERNET: u16 = 0x2006;
    pub(super) const UNKNOWN_GROUP: u16 = 0x200B;
    pub(super) const UNKNOWN_ETHERNET: u16 = 0x2010;
    pub(super) const FULL_IP: u16 = 0xE006;
    pub(super) const KNOWN_IP: u16 = 0xE00A;
    pub(super) const UNKNOWN_FUNCTION: u16 = 0xE00E;
    pub(super) const ERROR: u16 = 0xFFFF;
}

/// The functions that the program uses: without a protocol, with IPv4 and with IPv6.
#[derive(Default)]
pub(super) struct Functions([u32; 3]);

impl Functions {
    /// Starts or stops the use of functions.
    ///
    /// - `functions`: the bits of the functions.
    /// - `is_used`: the program uses the functions.
    fn set(&mut self, functions: u32, is_used: bool) {
        for used in &mut self.0 {
            *used = if is_used { *used | functions } else { *used & !functions };
        }
    }

    /// Returns the functions that the card has for a protocol, and those that the program uses.
    ///
    /// - `protocol`: the protocol.
    fn get(&self, protocol: Protocol) -> (u32, u32) {
        let supported = match protocol {
            Protocol::Ipv6 => function::ALL_IPV6,
            Protocol::Any | Protocol::Ipv4 => function::ALL_IPV4,
        };
        (supported, self.0[protocol as usize] & supported)
    }
}

/// The protocol of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Any,
    Ipv4,
    Ipv6,
}

/// A command, which becomes the answer.
struct Command<'a> {
    /// The header and the data.
    message: &'a mut Vec<u8>,
    protocol: Protocol,
}

/// The result of a command: a return code, or `None` if the command is too short.
type Code = Option<u16>;

/// Does a command, and changes it into the answer.
///
/// - `message`: the command, and then the answer.
/// - `functions`: the functions that the program uses.
/// - `card`: the card.
pub(super) fn execute(
    message: &mut Vec<u8>,
    functions: &mut Functions,
    card: &dyn Card,
) -> Result<(), Problem> {
    /// The party that starts a command.
    const HOST: u8 = 0;
    let header = message.first_chunk::<SHORT_HEADER>().ok_or(Problem::TooShort)?;
    let code = header[0];
    let protocol = match half(header, 0x0A) {
        Some(4) => Protocol::Ipv4,
        Some(6) => Protocol::Ipv6,
        _ => Protocol::Any,
    };
    let mut command = Command { message, protocol };
    let result = command.perform(code, functions, card).unwrap_or(result::INCORRECT_FORMAT);
    message[1] = HOST;
    store(message, RETURN_CODE, &result.to_be_bytes());
    let (supported, enabled) = functions.get(protocol);
    store(message, SUPPORTED, &supported.to_be_bytes());
    if message.len() >= DATA {
        store(message, ENABLED, &enabled.to_be_bytes());
    }
    Ok(())
}

impl Command<'_> {
    /// Returns the data of the command.
    fn data(&self) -> &[u8] {
        self.message.get(DATA..).unwrap_or_default()
    }

    /// Changes the length of the answer, and returns its data.
    ///
    /// - `length`: the length of the data.
    fn resize(&mut self, length: usize) -> &mut [u8] {
        self.message.resize(DATA + length, 0);
        &mut self.message[DATA..]
    }

    /// Does the command.
    ///
    /// - `code`: the code of the command.
    /// - `functions`: the functions that the program uses.
    /// - `card`: the card.
    fn perform(&mut self, code: u8, functions: &mut Functions, card: &dyn Card) -> Code {
        /// The codes of the commands.
        const START: u8 = 0x01;
        const STOP: u8 = 0x02;
        const ADD_ETHERNET: u8 = 0x21;
        const REMOVE_ETHERNET: u8 = 0x22;
        const ADD_GROUP: u8 = 0x23;
        const REMOVE_GROUP: u8 = 0x24;
        const ADD_NETWORK_NUMBER: u8 = 0x25;
        const REMOVE_NETWORK_NUMBER: u8 = 0x26;
        const ADD_IP: u8 = 0xB1;
        const QUERY_FUNCTIONS: u8 = 0xB2;
        const SET_FUNCTION: u8 = 0xB3;
        const ADD_IP_GROUP: u8 = 0xB4;
        const REMOVE_IP_GROUP: u8 = 0xB5;
        const SET_ROUTER: u8 = 0xB6;
        const REMOVE_IP: u8 = 0xB7;
        const SET_ADAPTER: u8 = 0xB8;
        const SET_DIAGNOSTICS: u8 = 0xB9;
        const MAKE_IPV6: u8 = 0xC3;
        match code {
            START => {
                functions.set(function::ADAPTER_PARAMETERS, true);
                card.start(true);
                self.message.truncate(SHORT_HEADER);
            }
            STOP => {
                functions.set(function::ADAPTER_PARAMETERS, false);
                card.start(false);
            }
            ADD_ETHERNET => return Some(ethernet_code(card.add(Address::Ethernet(self.mac()?)))),
            ADD_GROUP => return Some(ethernet_code(card.add(Address::Group(self.mac()?)))),
            REMOVE_ETHERNET if !card.remove(Address::Ethernet(self.mac()?)) => {
                return Some(result::UNKNOWN_ETHERNET);
            }
            REMOVE_GROUP if !card.remove(Address::Group(self.mac()?)) => {
                return Some(result::UNKNOWN_GROUP);
            }
            REMOVE_ETHERNET | REMOVE_GROUP | REMOVE_IP_GROUP | SET_DIAGNOSTICS => {}
            ADD_NETWORK_NUMBER | REMOVE_NETWORK_NUMBER => {
                self.resize(2);
            }
            ADD_IP => return self.add_ip(card),
            REMOVE_IP => return self.remove_ip(card),
            QUERY_FUNCTIONS => {
                functions.set(function::ADAPTER_PARAMETERS, true);
                self.resize(0);
            }
            SET_FUNCTION => return self.set_function(functions),
            // The program gets the packets for all groups.
            ADD_IP_GROUP => {
                self.resize(24);
            }
            SET_ROUTER => self.resize(1)[0] = 0,
            SET_ADAPTER => return self.set_adapter(card),
            MAKE_IPV6 => {
                let [a, b, c, d, e, f] = card.mac().0;
                self.resize(8).copy_from_slice(&[a | 0x02, b, c, d, e, f, 0xFF, 0xFE]);
            }
            _ => return Some(result::NOT_SUPPORTED),
        }
        Some(result::CORRECT)
    }

    /// Returns the Ethernet address of a command that registers one.
    fn mac(&self) -> Option<MacAddress> {
        bytes(self.data(), 4).map(MacAddress)
    }

    /// Returns the IP address of a command that registers one, the options, and the length of
    /// the data. The mask is between the address and the options.
    fn ip(&self) -> Result<Option<(IpAddr, u32, usize)>, u16> {
        let data = self.data();
        match self.protocol {
            Protocol::Ipv4 => Ok(bytes(data, 0)
                .zip(word(data, 8))
                .map(|(address, options)| (Ipv4Addr::from_octets(address).into(), options, 12))),
            Protocol::Ipv6 => Ok(bytes(data, 0)
                .zip(word(data, 32))
                .map(|(address, options)| (Ipv6Addr::from_octets(address).into(), options, 36))),
            Protocol::Any => Err(result::INCORRECT_VERSION),
        }
    }

    /// Registers an IP address of the program.
    ///
    /// - `card`: the card.
    fn add_ip(&mut self, card: &dyn Card) -> Code {
        /// The largest number of the options. They tell if the address belongs to the adapter, or
        /// if the program got it from a different system.
        const LARGEST_OPTION: u32 = 2;
        let (address, options, length) = match self.ip() {
            Ok(found) => found?,
            Err(code) => return Some(code),
        };
        if options > LARGEST_OPTION {
            return Some(result::UNKNOWN_FUNCTION);
        }
        let code = match card.add(Address::Ip(address)) {
            Ok(()) => result::CORRECT,
            Err(Refusal::Known) => result::KNOWN_IP,
            Err(Refusal::Full) => result::FULL_IP,
            Err(Refusal::Host) => result::ERROR,
        };
        self.resize(length);
        Some(code)
    }

    /// Removes an IP address of the program.
    ///
    /// - `card`: the card.
    fn remove_ip(&self, card: &dyn Card) -> Code {
        let (address, ..) = match self.ip() {
            Ok(found) => found?,
            Err(code) => return Some(code),
        };
        let is_known = card.remove(Address::Ip(address));
        Some(if is_known { result::CORRECT } else { result::UNKNOWN_IP })
    }

    /// Starts, stops or changes a function.
    ///
    /// - `functions`: the functions that the program uses.
    fn set_function(&mut self, functions: &mut Functions) -> Code {
        /// The operations. The card accepts others, but they have no effect.
        const START: u16 = 1;
        const STOP: u16 = 2;
        const OTHERS: [u16; 5] = [3, 4, 5, 6, 8];
        let data = self.data();
        let (function, length, operation) = (word(data, 0)?, half(data, 4)?, half(data, 6)?);
        if function & functions.get(self.protocol).0 == 0 {
            return Some(result::NOT_SUPPORTED);
        }
        let code = match operation {
            START | STOP => {
                functions.set(function, operation == START);
                result::CORRECT
            }
            _ if OTHERS.contains(&operation) => result::CORRECT,
            _ => result::UNKNOWN_FUNCTION,
        };
        // The length does not include the number of the function.
        let data = self.resize(usize::from(length).max(8) + 4);
        if code == result::CORRECT {
            store(data, 8, &code.to_be_bytes());
        }
        Some(code)
    }

    /// Reads or changes the properties of the adapter.
    ///
    /// - `card`: the card.
    fn set_adapter(&mut self, card: &dyn Card) -> Code {
        /// The operations.
        const QUERY: u32 = 0x0000_0001;
        const SET_MAC: u32 = 0x0000_0002;
        const CARD: u32 = 0x0000_0400;
        const ACCEPT_ALL: u32 = 0x0000_0800;
        const SET_ACCESS: u32 = 0x0001_0000;
        /// The operations that the card reports.
        const ALL: u32 = QUERY | SET_MAC | CARD | ACCEPT_ALL;
        /// The size of the header, and the length in it that does not include its first part.
        const HEADER: usize = 24;
        const FIRST_PART: usize = 8;
        /// A network with 100 megabits in each second.
        const FAST_ETHERNET: u8 = 1;
        /// An OSA card in the two directions at the same time.
        const OSA: [u8; 8] = [1, 0, 0, 3, 0, 0, 0, 5];

        let data = self.data();
        let operation = word(data, 0x0C)?;
        let parameter = word(data, HEADER);
        // The data after the header. The contents of the other bytes stay the same.
        let (length, parts): (_, &[(usize, &[u8])]) = match operation {
            QUERY => (20, &[(0, &[0, 0, 0, 1]), (4, &[FAST_ETHERNET]), (8, &ALL.to_be_bytes())]),
            // The card gives its address to the program. The program cannot change it here.
            SET_MAC if parameter? == 0 => {
                (18, &[(4, &[0, 0, 0, 6]), (8, &[0, 0, 0, 1]), (12, &card.mac().0)])
            }
            CARD => (12, &[(0, &OSA)]),
            ACCEPT_ALL => {
                card.accept_all(parameter? != 0);
                (0, &[])
            }
            SET_ACCESS => (0, &[]),
            _ => {
                store(&mut self.message[DATA..], 0x10, &result::UNKNOWN_FUNCTION.to_be_bytes());
                return Some(result::UNKNOWN_FUNCTION);
            }
        };
        let is_answer = !parts.is_empty();
        let all = ALL.to_be_bytes();
        let size = ((HEADER - FIRST_PART + length) as u16).to_be_bytes();
        let data = if is_answer { self.resize(HEADER + length) } else { &mut self.message[DATA..] };
        for (at, part) in parts {
            store(data, HEADER + at, part);
        }
        if is_answer {
            store(data, 0, &all);
            store(data, 8, &size);
        }
        if operation == SET_MAC {
            store(data, 4, &all);
        }
        store(data, 0x10, &result::CORRECT.to_be_bytes());
        Some(result::CORRECT)
    }
}

/// Returns the code for a command that registers an Ethernet address.
///
/// - `added`: the result of the card.
fn ethernet_code(added: Result<(), Refusal>) -> u16 {
    match added {
        Ok(()) => result::CORRECT,
        Err(Refusal::Known) => result::KNOWN_ETHERNET,
        Err(Refusal::Full) => result::FULL_ETHERNET,
        Err(Refusal::Host) => result::ERROR,
    }
}
