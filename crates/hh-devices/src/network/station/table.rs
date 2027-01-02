// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The table that tells which devices of a LAN adapter the program uses, and for what.

use std::error::Error;
use std::fmt;
use std::net::Ipv4Addr;
use std::ops::RangeInclusive;

use super::PORTS;
use crate::network::ethernet::MacAddress;

/// The protocols that a connection can use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The Internet Protocol, and other protocols with Ethernet frames.
    #[default]
    Ip,
    /// Systems Network Architecture.
    Sna,
}

/// The devices that the program uses for one connection to the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection {
    /// The number of the device from which the program reads. In the mode [`Mode::Ip`], it writes
    /// to the other device of the pair, whose number has a different last bit.
    pub device: u16,
    /// The protocol.
    pub mode: Mode,
    /// The port of the adapter.
    pub port: usize,
    /// The program gets the frames that are for no other connection.
    pub role: Role,
    /// The address of the program.
    pub address: Option<Ipv4Addr>,
}

impl Connection {
    /// Returns true if the program uses a device for this connection.
    ///
    /// - `device`: the number of the device.
    pub fn has(&self, device: u16) -> bool {
        match self.mode {
            Mode::Ip => self.device | 1 == device | 1,
            Mode::Sna => self.device == device,
        }
    }

    /// Returns the number of devices.
    pub fn devices(&self) -> usize {
        match self.mode {
            Mode::Ip => 2,
            Mode::Sna => 1,
        }
    }
}

/// Tells if a connection gets the frames that are for no other connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// It gets only the frames with its own address.
    #[default]
    Usual,
    /// It gets the other frames.
    Primary,
    /// It gets the other frames if the program does not use the primary connection.
    Secondary,
}

/// The properties of one port.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Port {
    /// The address of the host.
    pub mac: Option<MacAddress>,
    /// The networks that the host finds behind the port, with their prefix lengths.
    pub routes: Vec<(Ipv4Addr, u8)>,
}

/// The connections and the ports of an adapter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    /// The connections.
    pub connections: Vec<Connection>,
    /// The ports.
    pub ports: [Port; PORTS],
}

/// The reason why a table is not correct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableError {
    /// The line, from 1. It is zero if the error is not in one line.
    line: usize,
    problem: Problem,
}

/// An error in a table.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Problem {
    /// The line does not have all its parts. The text tells which one is missing.
    Missing(&'static str),
    /// A part is not correct.
    Incorrect(&'static str, String),
    /// The line has too many parts. The text is the first one.
    TooLong(String),
    /// Two lines have the same device.
    Twice(u16),
    /// The line has a mode that the adapter does not have.
    Mode(String),
    /// The table has no connection.
    Empty,
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: ", self.line)?;
        }
        match &self.problem {
            Problem::Missing(what) => write!(f, "{what} is missing"),
            Problem::Incorrect(what, text) => write!(f, "{text:?} is not {what}"),
            Problem::TooLong(text) => write!(f, "the line has too many parts, from {text:?}"),
            Problem::Twice(device) => write!(f, "the table has the device {device:04X} two times"),
            Problem::Mode(mode) => write!(f, "the adapter does not have the mode {mode:?}"),
            Problem::Empty => f.write_str("the table has no device"),
        }
    }
}

impl Error for TableError {}

/// The parts of a line.
struct Parts<'a>(std::str::SplitWhitespace<'a>);

impl<'a> Parts<'a> {
    /// Returns the next part, if the line has one.
    fn next(&mut self) -> Option<&'a str> {
        self.0.next()
    }

    /// Reads the next part.
    ///
    /// - `what`: what the part is, for an error.
    /// - `read`: reads the part. Its result is `None` if the part is not correct.
    fn read<T>(
        &mut self,
        what: &'static str,
        read: impl FnOnce(&str) -> Option<T>,
    ) -> Result<T, Problem> {
        let part = self.next().ok_or(Problem::Missing(what))?;
        read(part).ok_or_else(|| Problem::Incorrect(what, part.to_owned()))
    }

    /// Reads the number of a port.
    fn port(&mut self) -> Result<usize, Problem> {
        const NUMBERS: RangeInclusive<usize> = 0..=PORTS - 1;
        let read = |part: &str| part.parse().ok().filter(|port| NUMBERS.contains(port));
        self.read("the number of a port", read)
    }

    /// Reads an IPv4 address.
    fn address(&mut self) -> Result<Ipv4Addr, Problem> {
        self.read("an IPv4 address", |part| part.parse().ok())
    }

    /// Makes sure that the line has no more parts. A part that starts with `#` starts a comment.
    fn end(&mut self) -> Result<(), Problem> {
        match self.next() {
            Some(part) if !part.starts_with('#') => Err(Problem::TooLong(part.to_owned())),
            _ => Ok(()),
        }
    }
}

/// Changes a network mask into a prefix length. The result is `None` if the mask has a zero
/// before a one.
///
/// - `mask`: the mask.
pub fn prefix(mask: Ipv4Addr) -> Option<u8> {
    let mask = mask.to_bits();
    let length = mask.leading_ones();
    (mask.checked_shl(length).unwrap_or(0) == 0).then_some(length as u8)
}

impl Table {
    /// Reads a table.
    ///
    /// - `text`: the text of the file.
    pub fn read(text: &str) -> Result<Self, TableError> {
        let mut table = Self::default();
        // The character 1A is the end of a file in old operating systems.
        let text = text.split('\u{1A}').next().unwrap_or(text);
        for (line, text) in (1..).zip(text.lines()) {
            if !text.trim_start().starts_with(['*', '#']) {
                let parts = Parts(text.split_whitespace());
                table.read_line(parts).map_err(|problem| TableError { line, problem })?;
            }
        }
        if table.connections.is_empty() {
            return Err(TableError { line: 0, problem: Problem::Empty });
        }
        Ok(table)
    }

    /// Reads one line.
    ///
    /// - `parts`: the parts of the line.
    fn read_line(&mut self, mut parts: Parts<'_>) -> Result<(), Problem> {
        let Some(first) = parts.next() else { return Ok(()) };
        if first.eq_ignore_ascii_case("HWADD") {
            let port = parts.port()?;
            let read = |part: &str| part.parse().ok().filter(|mac: &MacAddress| mac.is_private());
            self.ports[port].mac = Some(parts.read("a private Ethernet address", read)?);
        } else if first.eq_ignore_ascii_case("ROUTE") {
            let port = parts.port()?;
            let address = parts.address()?;
            let read = |part: &str| part.parse().ok().and_then(prefix);
            let prefix = parts.read("a network mask", read)?;
            // The user can give the address of one computer in the network.
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            let network = Ipv4Addr::from_bits(address.to_bits() & mask);
            self.ports[port].routes.push((network, prefix));
        } else {
            self.read_connection(first, &mut parts)?;
        }
        parts.end()
    }

    /// Reads a line with a device.
    ///
    /// - `device`: the first part.
    /// - `parts`: the other parts.
    fn read_connection(&mut self, device: &str, parts: &mut Parts<'_>) -> Result<(), Problem> {
        let number = u16::from_str_radix(device, 16).ok().filter(|_| device.len() <= 4);
        let what = "a device number, HWADD or ROUTE";
        let device = number.ok_or_else(|| Problem::Incorrect(what, device.to_owned()))?;
        let mode = parts.next().ok_or(Problem::Missing("the mode"))?;
        let mode = match mode.to_ascii_uppercase().as_str() {
            "IP" => Mode::Ip,
            "SNA" => Mode::Sna,
            _ => return Err(Problem::Mode(mode.to_owned())),
        };
        let mut connection = Connection { device, mode, port: 0, role: Role::Usual, address: None };
        if self.connections.iter().any(|other| other.has(device) || connection.has(other.device)) {
            return Err(Problem::Twice(device));
        }
        connection.port = parts.port()?;
        let role = |part: &str| {
            Some(match part.to_ascii_uppercase().as_str() {
                "PRI" => Role::Primary,
                "SEC" => Role::Secondary,
                "NO" => Role::Usual,
                _ => return None,
            })
        };
        let is_end =
            |parts: &Parts<'_>| parts.0.clone().next().is_none_or(|part| part.starts_with('#'));
        if mode == Mode::Ip && !is_end(parts) {
            connection.role = parts.read("PRI, SEC or NO", role)?;
            if !is_end(parts) {
                connection.address = Some(parts.address()?);
            }
        }
        self.connections.push(connection);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_has_devices_ports_and_routes() {
        let table = Table::read(
            "* A comment\n\
             \x20 0400 IP 00 PRI 172.21.3.32\n\
             0403 ip 0 sec 172.21.3.33 # the other system\n\n\
             0404 IP 01 NO\n0406 IP 1 # no role\n\
             \x1Aend",
        )
        .unwrap();
        let first = Connection {
            device: 0x400,
            mode: Mode::Ip,
            port: 0,
            role: Role::Primary,
            address: Some(Ipv4Addr::new(172, 21, 3, 32)),
        };
        assert_eq!(table.connections[0], first);
        let second = table.connections[1];
        assert_eq!((second.device, second.role), (0x403, Role::Secondary));
        assert!(second.has(0x402) && !second.has(0x404));
        for (index, device) in [(2, 0x404), (3, 0x406)] {
            let other =
                Connection { device, mode: Mode::Ip, port: 1, role: Role::Usual, address: None };
            assert_eq!(table.connections[index], other);
        }
        let table = Table::read("0E44 SNA 00\n0E45 sna 1 # the other system\n0E46 IP 0").unwrap();
        let second = table.connections[1];
        assert_eq!((second.device, second.mode, second.port), (0xE45, Mode::Sna, 1));
        assert_eq!(table.connections.iter().map(Connection::devices).sum::<usize>(), 4);
    }

    #[test]
    fn a_table_has_properties_of_ports() {
        let table = Table::read(
            "0400 IP 0\nHWADD 01 02:00:FE:DF:00:43\n\
             ROUTE 00 172.21.3.40 255.255.255.224\nROUTE 0 1.2.3.4 0.0.0.0",
        )
        .unwrap();
        assert_eq!(table.ports[1].mac, "02:00:FE:DF:00:43".parse().ok());
        let routes = [(Ipv4Addr::new(172, 21, 3, 32), 27), (Ipv4Addr::UNSPECIFIED, 0)];
        assert_eq!(table.ports[0], Port { mac: None, routes: routes.to_vec() });
    }

    #[test]
    fn a_table_can_be_incorrect() {
        for (text, error) in [
            ("# nothing", "the table has no device"),
            ("\n0400", "line 2: the mode is missing"),
            ("0400 IP", "line 1: the number of a port is missing"),
            ("0400 IP 4", "line 1: \"4\" is not the number of a port"),
            ("0400 IP 0 X", "line 1: \"X\" is not PRI, SEC or NO"),
            ("0400 IP 0 NO 1.2.3", "line 1: \"1.2.3\" is not an IPv4 address"),
            ("0400 IP 0 NO 1.2.3.4 5", "line 1: the line has too many parts, from \"5\""),
            ("0400 IP 0\n0401 IP 0", "line 2: the table has the device 0401 two times"),
            ("0400 SNA 0\n0401 IP 0", "line 2: the table has the device 0401 two times"),
            ("0400 SNA 0 PRI", "line 1: the line has too many parts, from \"PRI\""),
            ("0400 TR 0", "line 1: the adapter does not have the mode \"TR\""),
            ("LINK 0", "line 1: \"LINK\" is not a device number, HWADD or ROUTE"),
            ("HWADD 0 00:00:FE:DF:00:43", "line 1: \"00:00:FE:DF:00:43\" is not a private"),
            ("ROUTE 0 1.2.3.4 255.0.255.0", "line 1: \"255.0.255.0\" is not a network mask"),
        ] {
            let found = Table::read(text).unwrap_err().to_string();
            assert!(found.starts_with(error), "{found}");
        }
    }

    #[test]
    fn a_mask_has_its_ones_first() {
        for length in 0..=32 {
            let mask = Ipv4Addr::from_bits(u32::MAX.checked_shl(32 - length).unwrap_or(0));
            assert_eq!(prefix(mask), Some(length as u8));
        }
        assert_eq!(prefix(Ipv4Addr::new(0, 0, 0, 1)), None);
    }
}
