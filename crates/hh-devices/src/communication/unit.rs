// SPDX-License-Identifier: QPL-1.0
// COMM3705.C   (C) Copyright Roger Bowler, 2008-2012
//              (C) Copyright MHP, 2007 (see below)
// comm3705.c - (C) Copyright 2007 by MHP <ikj1234i at yahoo dot com>
// Translated to Rust from comm3705.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The messages between the program and a 3705 controller.
//!
//! A message has a header with the addresses, a header with the properties of the request, and
//! the request. IBM calls this a path information unit.

use std::fmt;

/// The number of bytes before a message in a block for the program. The first byte contains this
/// number.
pub const PADDING: usize = 28;
/// The length of the header with the addresses, in the two formats.
const ADDRESS_HEADER: usize = 10;
/// The length of the header with the properties.
const PROPERTIES: usize = 3;
/// The length of the two headers.
pub const HEADERS: usize = ADDRESS_HEADER + PROPERTIES;
/// The subarea of the control point in the program, if the message does not contain it.
const CONTROL_SUBAREA: u16 = 1 << SUBAREA_SHIFT;
/// The number of bits after the subarea in an address.
pub const SUBAREA_SHIFT: u32 = 11;

/// The flags in the first byte of the properties.
pub mod first {
    /// This is a response, and not a request.
    pub const RESPONSE: u8 = 0x80;
    /// If one of these bits is one, the request does not contain data for the terminal.
    pub const NOT_DATA: u8 = 0x7C;
    /// The request has a format, and starts with a code.
    pub const FORMATTED: u8 = 0x08;
    /// The first message of a chain.
    pub const BEGINS_CHAIN: u8 = 0x02;
    /// The last message of a chain.
    pub const ENDS_CHAIN: u8 = 0x01;
}

/// The codes at the start of a request.
pub mod request {
    /// Starts a controller. The second byte is different for a controller and a terminal unit.
    pub const ACTIVATE_UNIT: u8 = 0x11;
    /// Stops a controller.
    pub const DEACTIVATE_UNIT: u8 = 0x12;
    /// Starts a terminal.
    pub const ACTIVATE_TERMINAL: u8 = 0x0D;
    /// Stops a terminal.
    pub const DEACTIVATE_TERMINAL: u8 = 0x0E;
    /// Starts a session with an application.
    pub const BIND: u8 = 0x31;
    /// Ends a session with an application.
    pub const UNBIND: u8 = 0x32;
    /// The person at the terminal wants to interrupt the application.
    pub const SIGNAL: u8 = 0xC9;
    /// The first byte of the requests that control the network. They have three bytes.
    pub const NETWORK: u8 = 0x01;
    /// Connects a unit.
    pub const CONTACT: [u8; 3] = [NETWORK, 2, 0x01];
    /// Ends a connection immediately.
    pub const ABANDON: [u8; 3] = [NETWORK, 2, 0x0F];
    /// Permits that the units call.
    pub const ACCEPT_CALLS: [u8; 3] = [NETWORK, 2, 0x16];
    /// Gives a network address to a unit.
    pub const ASSIGN_ADDRESS: [u8; 3] = [NETWORK, 2, 0x19];
    /// A unit is connected.
    pub const CONTACTED: [u8; 3] = [NETWORK, 2, 0x80];
    /// A unit does not operate.
    pub const INOPERATIVE: [u8; 3] = [NETWORK, 2, 0x81];
    /// A unit calls.
    pub const REQUEST_CONTACT: [u8; 3] = [NETWORK, 2, 0x84];
}

/// The names of the requests, for the operator.
const NAMES: [(&[u8], &str); 26] = [
    (&[request::ACTIVATE_UNIT], "ACTPU"),
    (&[request::DEACTIVATE_UNIT], "DACTPU"),
    (&[request::ACTIVATE_TERMINAL], "ACTLU"),
    (&[request::DEACTIVATE_TERMINAL], "DACTLU"),
    (&[request::BIND], "BIND"),
    (&[request::UNBIND], "UNBIND"),
    (&[request::SIGNAL], "SIG"),
    (&[0xA0], "SDT"),
    (&[0xA1], "CLEAR"),
    (&request::CONTACT, "CONTACT"),
    (&[1, 2, 0x02], "DISCONTACT"),
    (&[1, 2, 0x03], "IPLINIT"),
    (&[1, 2, 0x04], "IPLTEXT"),
    (&[1, 2, 0x05], "IPLFINAL"),
    (&[1, 2, 0x0A], "ACTLINK"),
    (&[1, 2, 0x0B], "DACTLINK"),
    (&request::ABANDON, "ABCONN"),
    (&[1, 2, 0x11], "SETCV"),
    (&request::ACCEPT_CALLS, "ACTCONNIN"),
    (&[1, 2, 0x17], "DACTCONNIN"),
    (&request::ASSIGN_ADDRESS, "ANA"),
    (&[1, 2, 0x1A], "FNA"),
    (&[1, 2, 0x1B], "REQDISCONT"),
    (&request::CONTACTED, "CONTACTED"),
    (&request::INOPERATIVE, "INOP"),
    (&request::REQUEST_CONTACT, "REQCONT"),
];

/// The format of the header with the addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The format of a controller 3705, which has complete addresses.
    Complete,
    /// The format of a controller 3791 on a channel. The addresses have one byte. The value
    /// contains the bits of the subarea of the controller.
    Local(u16),
}

/// A message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    /// The two bytes before the addresses. The low four bits of the first byte tell if the
    /// message is complete and if it has priority.
    pub flags: [u8; 2],
    /// The address of the receiver.
    pub destination: u16,
    /// The address of the sender.
    pub origin: u16,
    /// The number of the message.
    pub sequence: u16,
    /// The properties of the request.
    pub properties: [u8; PROPERTIES],
    /// The request, or the data.
    pub request: Vec<u8>,
}

impl Unit {
    /// Reads a message of the program. The result is `None` if the block does not contain a
    /// complete message.
    ///
    /// - `format`: the format of the controller. The program can always use the complete format.
    /// - `block`: the data of the command.
    pub fn read(format: Format, block: &[u8]) -> Option<Self> {
        let (header, rest) = block.split_at_checked(ADDRESS_HEADER)?;
        let word = |index: usize| u16::from_be_bytes([header[index], header[index + 1]]);
        let (length, unit) = match format {
            Format::Local(subarea) if header[4] & 0xF0 == 0x20 => {
                let unit = Self {
                    flags: [0x10 | header[4] & 0x0F, header[5]],
                    destination: subarea | u16::from(header[6]),
                    origin: CONTROL_SUBAREA | u16::from(header[7]),
                    sequence: word(8),
                    ..Self::default()
                };
                (usize::from(word(0)).checked_sub(ADDRESS_HEADER)?, unit)
            }
            _ if header[0] & 0xF0 == 0x10 => {
                let unit = Self {
                    flags: [header[0], header[1]],
                    destination: word(2),
                    origin: word(4),
                    sequence: word(6),
                    ..Self::default()
                };
                (word(8).into(), unit)
            }
            _ => return None,
        };
        let (properties, request) = rest.get(..length)?.split_first_chunk()?;
        Some(Self { properties: *properties, request: request.to_vec(), ..unit })
    }

    /// Writes the message as a block for the program.
    ///
    /// - `format`: the format of the controller.
    /// - `block`: the buffer. The function replaces its contents.
    pub fn write(&self, format: Format, block: &mut Vec<u8>) {
        // The largest message is one terminal block, which is shorter than this number.
        let length = (PROPERTIES + self.request.len()) as u16;
        let [sequence_high, sequence_low] = self.sequence.to_be_bytes();
        block.clear();
        block.resize(PADDING, 0);
        match format {
            Format::Complete => {
                block[0] = PADDING as u8;
                block.extend(self.flags);
                block.extend(self.destination.to_be_bytes());
                block.extend(self.origin.to_be_bytes());
                block.extend([sequence_high, sequence_low]);
                block.extend(length.to_be_bytes());
            }
            Format::Local(_) => {
                let length = length + ADDRESS_HEADER as u16;
                block[..2].copy_from_slice(&(length + PADDING as u16).to_be_bytes());
                block.extend(length.to_be_bytes());
                block.extend([0, 0, 0x20 | self.flags[0] & 0x0F, self.flags[1]]);
                // This format has only the address in the subarea.
                block.extend([self.destination as u8, self.origin as u8]);
                block.extend([sequence_high, sequence_low]);
            }
        }
        block.extend(self.properties);
        block.extend(&self.request);
    }

    /// Returns true if this is a request, and not a response.
    pub fn is_request(&self) -> bool {
        self.properties[0] & first::RESPONSE == 0
    }

    /// Returns the request if it starts with a code. The result is empty for data.
    pub fn command(&self) -> &[u8] {
        if self.properties[0] & first::FORMATTED == 0 { &[] } else { &self.request }
    }
}

impl fmt::Display for Unit {
    /// Writes the headers, the start of the request, and the name of the request.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [f0, f1] = self.flags;
        let (destination, origin) = (self.destination, self.origin);
        write!(f, "{f0:02X}{f1:02X} {destination:04X} {origin:04X} {:04X} ", self.sequence)?;
        for part in [&self.properties[..], &self.request[..self.request.len().min(3)]] {
            part.iter().try_for_each(|byte| write!(f, "{byte:02X}"))?;
            f.write_str(" ")?;
        }
        let name = NAMES.iter().find(|(code, _)| self.command().starts_with(code));
        f.write_str(name.map_or("data", |(_, name)| name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a message for the tests.
    fn unit() -> Unit {
        Unit {
            flags: [0x1C, 0],
            destination: 0x0801,
            origin: 0x3802,
            sequence: 0x0102,
            properties: [0x0B, 0x80, 0],
            request: request::CONTACT.to_vec(),
        }
    }

    #[test]
    fn a_controller_uses_complete_addresses() {
        let mut block = vec![9; 100];
        unit().write(Format::Complete, &mut block);
        assert_eq!(block[..PADDING], [&[28][..], &[0; 27]].concat());
        let expected = [0x1C, 0, 8, 1, 0x38, 2, 1, 2, 0, 6, 0x0B, 0x80, 0, 1, 2, 1];
        assert_eq!(block[PADDING..], expected);
        for format in [Format::Complete, Format::Local(0x1800)] {
            assert_eq!(Unit::read(format, &expected), Some(unit()));
        }
        // The program can write more bytes than the message has, but not less.
        assert_eq!(Unit::read(Format::Complete, &[&expected[..], &[7]].concat()), Some(unit()));
        assert_eq!(Unit::read(Format::Complete, &expected[..15]), None);
        assert_eq!(Unit::read(Format::Complete, &expected[..9]), None);
        assert_eq!(Unit::read(Format::Complete, &[0x2C; 50]), None);
        assert_eq!(unit().to_string(), "1C00 0801 3802 0102 0B8000 010201 CONTACT");
    }

    #[test]
    fn a_local_controller_uses_short_addresses() {
        let mut block = Vec::new();
        unit().write(Format::Local(0x1800), &mut block);
        assert_eq!(block[..PADDING], [&[0, 44][..], &[0; 26]].concat());
        let expected = [0, 16, 0, 0, 0x2C, 0, 1, 2, 1, 2, 0x0B, 0x80, 0, 1, 2, 1];
        assert_eq!(block[PADDING..], expected);
        let read = Unit { destination: 0x1801, origin: 0x0802, ..unit() };
        assert_eq!(Unit::read(Format::Local(0x1800), &expected), Some(read));
        assert_eq!(Unit::read(Format::Complete, &expected), None);
        assert_eq!(Unit::read(Format::Local(0), &[0, 5, 0, 0, 0x2C, 0, 1, 2, 1, 2, 0]), None);
    }

    #[test]
    fn data_have_no_name() {
        let data = Unit { properties: [3, 0x90, 0x20], request: vec![0x11], ..unit() };
        assert_eq!(data.to_string(), "1C00 0801 3802 0102 039020 11 data");
        assert!(data.command().is_empty() && data.is_request());
    }
}
