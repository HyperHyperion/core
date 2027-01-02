// SPDX-License-Identifier: QPL-1.0
// NETSUPP.C   (C) Copyright "Fish" (David B. Trout), 2017
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from netsupp.c and ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Ethernet frames, and the checksums of the IP packets in them.

use std::fmt;
use std::net::Ipv4Addr;
use std::str::FromStr;

/// The length of the header of a frame.
pub(super) const HEADER: usize = 14;
/// The position of the type of a frame.
const TYPE: usize = 12;
/// A field with a smaller value contains the length of the data, not their type.
const SMALLEST_TYPE: u16 = 0x0600;
/// The start of data that have a type of their own (Subnetwork Access Protocol).
const TYPED_DATA: [u8; 6] = [0xAA, 0xAA, 3, 0, 0, 0];
/// The service access point of Systems Network Architecture.
const SNA_SERVICE: u8 = 0x04;

/// The address of a network adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacAddress(pub [u8; 6]);

impl MacAddress {
    /// Returns true if a user can give this address to one adapter. Other addresses are for
    /// groups of adapters, or belong to a manufacturer.
    pub fn is_private(self) -> bool {
        self.0[0] & 0b11 == 0b10
    }

    /// Returns the address whose last byte is one larger.
    #[must_use]
    pub fn next(mut self) -> Self {
        self.0[5] = self.0[5].wrapping_add(1);
        self
    }

    /// Returns true if the address is for a group of computers that use version 4 of the
    /// Internet Protocol.
    fn is_ipv4_multicast(self) -> bool {
        self.0[..3] == [0x01, 0x00, 0x5E]
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

/// The text is not an address of a network adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotMacAddress;

impl FromStr for MacAddress {
    type Err = NotMacAddress;

    /// Reads six hexadecimal numbers with colons between them.
    ///
    /// - `text`: the text.
    fn from_str(text: &str) -> Result<Self, NotMacAddress> {
        let mut address = [0; 6];
        let mut parts = text.split(':');
        for byte in &mut address {
            let part = parts.next().filter(|part| matches!(part.len(), 1 | 2));
            let part = part.ok_or(NotMacAddress)?;
            *byte = u8::from_str_radix(part, 16).map_err(|_| NotMacAddress)?;
        }
        if parts.next().is_some() { Err(NotMacAddress) } else { Ok(Self(address)) }
    }
}

/// The information in a frame that tells which computer gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The frame is for the computer with this IP address. The frame contains an IP packet, or
    /// asks for the Ethernet address of the computer.
    Ip(Ipv4Addr),
    /// The frame tells the computer with this Ethernet address which IP address it has.
    Adapter(MacAddress),
    /// The frame contains data of Systems Network Architecture.
    Sna,
    /// A different protocol.
    Other,
}

/// A frame, without the frame check sequence.
#[derive(Clone, Copy)]
pub struct Frame<'a>(&'a [u8]);

impl<'a> Frame<'a> {
    /// Examines a frame. The result is `None` if it has no complete header.
    ///
    /// - `data`: the frame.
    pub fn new(data: &'a [u8]) -> Option<Self> {
        (data.len() >= HEADER).then_some(Self(data))
    }

    /// Returns the data.
    pub fn data(self) -> &'a [u8] {
        self.0
    }

    /// Returns the address of the group if the frame is for a group of computers that use
    /// version 4 of the Internet Protocol.
    pub fn ipv4_group(self) -> Option<MacAddress> {
        let address = self.0.first_chunk().copied().map(MacAddress)?;
        address.is_ipv4_multicast().then_some(address)
    }

    /// Returns the type of the data, and the data.
    fn contents(self) -> (u16, &'a [u8]) {
        let data = &self.0[HEADER..];
        match number(self.0, TYPE) {
            length if length >= SMALLEST_TYPE => (length, data),
            _ => match data.strip_prefix(&TYPED_DATA) {
                Some(typed) if typed.len() >= 2 => (number(typed, 0), &typed[2..]),
                _ => (0, data),
            },
        }
    }

    /// Returns the information that tells which computer gets the frame.
    pub fn target(self) -> Target {
        let (protocol, data) = self.contents();
        let ip = |at: usize| match data.get(at..at + 4) {
            Some(&[a, b, c, d]) => Target::Ip(Ipv4Addr::new(a, b, c, d)),
            _ => Target::Other,
        };
        match protocol {
            0x0800 => ip(16),
            // The Address Resolution Protocol, and the same protocol in the other direction.
            0x0806 => ip(24),
            0x8035 => match data.get(18..).and_then(<[u8]>::first_chunk) {
                Some(&address) => Target::Adapter(MacAddress(address)),
                None => Target::Other,
            },
            0x80D5 => Target::Sna,
            0 if data.iter().take(2).any(|service| service & 0xFE == SNA_SERVICE) => Target::Sna,
            _ => Target::Other,
        }
    }
}

/// Puts an address into a frame as its source, if the source is zero.
///
/// - `frame`: the frame, which has a complete header.
/// - `address`: the address.
pub fn complete_source(frame: &mut [u8], address: MacAddress) {
    let source = &mut frame[6..TYPE];
    if *source == [0; 6] {
        source.copy_from_slice(&address.0);
    }
}

/// Reads two bytes as a number. The caller makes sure that they exist.
///
/// - `data`: the data.
/// - `at`: the position.
fn number(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

/// Adds the 16-bit words of some data, and returns the sum without its carries.
///
/// The data can be longer than all packets. The sum is the same for all sequences of the bytes
/// in a number. Thus the function can add numbers of the host, and the compiler can use vectors.
///
/// - `data`: the data. If their length is odd, a zero follows them.
pub(super) fn sum(data: &[u8]) -> u64 {
    let (words, rest) = data.as_chunks();
    let mut last = [0; 4];
    last[..rest.len()].copy_from_slice(rest);
    let sum: u64 = words.iter().map(|&word| u64::from(u32::from_ne_bytes(word))).sum();
    fold(sum + u64::from(u32::from_ne_bytes(last)))
}

/// Adds the carries of a sum to the sum. The result has 16 bits.
///
/// - `sum`: the sum.
fn fold(mut sum: u64) -> u64 {
    while sum > 0xFFFF {
        sum = (sum >> 16) + (sum & 0xFFFF);
    }
    sum
}

/// Changes a sum into the bytes of a checksum.
///
/// - `sum`: the sum.
pub(super) fn checksum(sum: u64) -> [u8; 2] {
    (!(fold(sum) as u16)).to_ne_bytes()
}

/// Calculates the checksums of the IP packet in a frame, if the program did not do this.
///
/// - `frame`: the frame.
pub fn complete_checksums(frame: &mut [u8]) {
    /// The length of the header of an IP packet without options.
    const SHORTEST: usize = 20;
    /// The position of the checksum in the header.
    const CHECKSUM: usize = 10;
    /// The bits that tell that the packet is only a part of the data.
    const IS_PART: u16 = 0x3FFF;
    let Some((header, packet)) = frame.split_at_mut_checked(HEADER) else { return };
    let is_ipv4 = header[TYPE..] == [8, 0] && packet.len() >= SHORTEST && packet[0] >> 4 == 4;
    if !is_ipv4 || number(packet, CHECKSUM) != 0 {
        return;
    }
    let (start, end) = (usize::from(packet[0] & 15) * 4, number(packet, 2).into());
    let is_part = number(packet, 6) & IS_PART != 0;
    let protocol = packet[9];
    let Some((header, data)) =
        packet.get_mut(..end).and_then(|packet| packet.split_at_mut_checked(start))
    else {
        return;
    };
    if header.len() < SHORTEST {
        return;
    }
    // The checksum of a part is not possible, because it includes the other parts.
    if !is_part {
        complete_data_checksum(protocol, &header[12..SHORTEST], data);
    }
    let value = checksum(sum(header));
    header[CHECKSUM..][..2].copy_from_slice(&value);
}

/// Calculates the checksum of the data in an IP packet.
///
/// - `protocol`: the protocol of the data.
/// - `addresses`: the two addresses of the packet.
/// - `data`: the data.
fn complete_data_checksum(protocol: u8, addresses: &[u8], data: &mut [u8]) {
    /// The numbers of the protocols.
    const ICMP: u8 = 1;
    const TCP: u8 = 6;
    const UDP: u8 = 17;
    let (position, data) = match protocol {
        ICMP => (2, data),
        TCP => (16, data),
        UDP if data.len() >= 8 => {
            let length = usize::from(number(data, 4)).min(data.len());
            (6, &mut data[..length])
        }
        _ => return,
    };
    let length = data.len() as u16;
    let Some(field) = data.get_mut(position..position + 2) else { return };
    field.fill(0);
    let mut total = sum(data);
    if protocol != ICMP {
        let [high, low] = length.to_be_bytes();
        total += sum(addresses) + sum(&[0, protocol, high, low]);
    }
    let value = match checksum(total) {
        // For UDP, zero means that there is no checksum.
        [0, 0] if protocol == UDP => [0xFF; 2],
        value => value,
    };
    data[position..][..2].copy_from_slice(&value);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a frame.
    ///
    /// - `protocol`: the type.
    /// - `data`: the data.
    fn frame(protocol: u16, data: &[u8]) -> Vec<u8> {
        [&[2; 12], protocol.to_be_bytes().as_slice(), data].concat()
    }

    /// Adds 16-bit words in the simplest manner.
    ///
    /// - `data`: the data.
    fn simple_sum(data: &[u8]) -> u16 {
        let sum = data.chunks(2).fold(0, |sum, word| {
            let word = [word[0], word.get(1).copied().unwrap_or(0)];
            sum + u32::from(u16::from_be_bytes(word))
        });
        fold(sum.into()) as u16
    }

    #[test]
    fn an_address_has_six_numbers() {
        let address: MacAddress = "02:00:5e:0:1F:ff".parse().unwrap();
        assert_eq!(address, MacAddress([2, 0, 0x5E, 0, 0x1F, 0xFF]));
        assert_eq!(address.next().to_string(), "02:00:5E:00:1F:00");
        assert!(address.is_private());
        for text in ["", "02:00:5E:00:1F", "02:00:5E:00:1F:FF:01", "02:00:5E:00:1F:FG", "2:::::"] {
            assert_eq!(text.parse::<MacAddress>(), Err(NotMacAddress), "{text}");
        }
        for first in [0x00, 0x01, 0x03] {
            assert!(!MacAddress([first, 0, 0, 0, 0, 1]).is_private());
        }
    }

    #[test]
    fn a_frame_tells_which_computer_gets_it() {
        let data: Vec<u8> = (0..40).collect();
        let target = |protocol, data: &[u8]| {
            let frame = frame(protocol, data);
            Frame::new(&frame).unwrap().target()
        };
        let ip = |first| Target::Ip(Ipv4Addr::new(first, first + 1, first + 2, first + 3));
        assert_eq!(target(0x0800, &data), ip(16));
        assert_eq!(target(0x0806, &data), ip(24));
        let typed = [&[0xAA, 0xAA, 3, 0, 0, 0, 8, 6], data.as_slice()].concat();
        assert_eq!(target(48, &typed), ip(24));
        let address = MacAddress([18, 19, 20, 21, 22, 23]);
        assert_eq!(target(0x8035, &data), Target::Adapter(address));
        for (protocol, data) in [(0x80D5, [1, 2, 3]), (3, [4, 8, 3]), (3, [8, 5, 3])] {
            assert_eq!(target(protocol, &data), Target::Sna);
        }
        for (protocol, data) in [(0x86DD, [4, 4, 4]), (3, [0x42, 0x42, 3]), (0x0800, [1, 2, 3])] {
            assert_eq!(target(protocol, &data), Target::Other);
        }
        assert!(Frame::new(&[0; 13]).is_none());
    }

    #[test]
    fn the_sum_is_the_same_as_the_simple_sum() {
        let data: Vec<u8> = (0..1999_u32).map(|n| (n * 167 + (n >> 5)) as u8).collect();
        for length in (0..70).chain([1998, 1999]) {
            let expected = simple_sum(&data[..length]).to_be_bytes();
            assert_eq!((sum(&data[..length]) as u16).to_ne_bytes(), expected, "{length}");
        }
        assert_eq!(sum(&[0xFF; 0x1_0000]), 0xFFFF);
    }

    #[test]
    fn the_adapter_calculates_the_absent_checksums() {
        for (protocol, position) in [(1, 2), (6, 16), (17, 6)] {
            let mut data: Vec<u8> = (1..=31).collect();
            data[4..6].copy_from_slice(&[0, 31]);
            let mut packet = vec![0x45, 0, 0, 51, 0, 1, 0x40, 0, 64, protocol, 0, 0];
            packet.extend([10, 0, 0, 1, 10, 0, 0, 2]);
            packet.extend(&data);
            // Ethernet frames that are too short have more bytes at the end.
            packet.extend([9; 3]);
            let mut result = frame(0x0800, &packet);
            complete_checksums(&mut result);
            let (header, data) = result[HEADER..].split_at(20);
            assert_eq!(simple_sum(header), 0xFFFF);
            let pseudo = if protocol == 1 { 0 } else { u32::from(protocol) + 31 };
            let pseudo = [&pseudo.to_be_bytes(), &header[12..]].concat();
            let pseudo = if protocol == 1 { &[] } else { pseudo.as_slice() };
            assert_eq!(simple_sum(&[pseudo, &data[..31]].concat()), 0xFFFF);
            assert_ne!(data[position..position + 2], [0, 0]);
            assert_eq!(data[31..], [9; 3]);

            // A part of a packet gets only the checksum of the header.
            packet[6] = 0x20;
            let mut result = frame(0x0800, &packet);
            complete_checksums(&mut result);
            assert_eq!(simple_sum(&result[HEADER..][..20]), 0xFFFF);
            assert_eq!(result[HEADER + 20..], packet[20..]);

            packet[10] = 1;
            let original = frame(0x0800, &packet);
            let mut result = original.clone();
            complete_checksums(&mut result);
            assert_eq!(result, original);
        }
    }

    #[test]
    fn incorrect_packets_do_not_change() {
        let mut packet = [0_u8; 30];
        for (start, length) in [(0x45, 31), (0x45, 10), (0x44, 30), (0x4F, 30), (0x65, 30)] {
            (packet[0], packet[3], packet[9]) = (start, length, 17);
            let original = frame(0x0800, &packet);
            let mut result = original.clone();
            complete_checksums(&mut result);
            assert_eq!(result, original, "{start:X} {length}");
        }
        complete_checksums(&mut [0; 5]);
    }
}
