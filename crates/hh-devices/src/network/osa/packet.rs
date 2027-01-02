// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// QETH.H       (C) Copyright Jan Jaeger,   2010-2012
// Translated to Rust from qeth.c and qeth.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The packets and the frames in the data queues. Each one has a header with 32 bytes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::addresses::Receivers;
use super::message::{bytes, half, store};
use crate::network::ethernet::{self, MacAddress};

/// The size of the header.
pub(super) const HEADER: usize = 32;
/// The type of a header before an IP packet.
const IP: u8 = 1;
/// The type of a header before an Ethernet frame.
const ETHERNET: u8 = 2;
/// The length of the header of an IPv6 packet.
const IPV6_HEADER: usize = 40;

/// The header that the program stored before its packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Output {
    /// An Ethernet frame.
    Ethernet,
    /// An IP packet.
    Ip {
        /// The packet has the header of an Ethernet frame.
        is_frame: bool,
        /// The packet is an IPv6 packet.
        is_ipv6: bool,
    },
}

impl Output {
    /// Reads a header. It returns the type of the data and their length, or `None` if the card
    /// does not have this type.
    ///
    /// - `header`: the header.
    pub(super) fn read(header: &[u8; HEADER]) -> Option<(Self, usize)> {
        let length = |at: usize| usize::from(u16::from_be_bytes([header[at], header[at + 1]]));
        match header[0] {
            ETHERNET => Some((Self::Ethernet, length(6))),
            IP => {
                let (is_frame, is_ipv6) = (header[1] & 0x10 != 0, header[1] & 0x80 != 0);
                Some((Self::Ip { is_frame, is_ipv6 }, length(8)))
            }
            _ => None,
        }
    }

    /// Returns the part of the data that goes to the host. The result is `None` if the host
    /// cannot use the data.
    ///
    /// - `data`: the data after the header.
    pub(super) fn contents(self, data: &[u8]) -> Option<&[u8]> {
        /// The protocols in an Ethernet frame.
        const PROTOCOL_IPV4: u16 = 0x0800;
        const PROTOCOL_TAG: u16 = 0x8100;
        let Self::Ip { is_frame: true, is_ipv6 } = self else { return Some(data) };
        let protocol = half(data, ethernet::HEADER - 2)?;
        // The host gets only IP packets. Thus it cannot answer the questions of the program
        // about Ethernet addresses.
        if !is_ipv6 && protocol != PROTOCOL_IPV4 {
            return None;
        }
        let tag = if protocol == PROTOCOL_TAG { 4 } else { 0 };
        data.get(ethernet::HEADER + tag..)
    }
}

/// Makes the header of a frame for the program.
///
/// - `receivers`: the computers that get the frame.
/// - `length`: the length of the frame.
pub(super) fn ethernet_header(receivers: Receivers, length: u16) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    header[0] = ETHERNET;
    header[3] = match receivers {
        Receivers::None => 0,
        Receivers::Group => 1,
        Receivers::All => 2,
        Receivers::One => 3,
    };
    store(&mut header, 6, &length.to_be_bytes());
    header
}

/// Returns the address to which an IP packet goes, or `None` if it is not an IP packet.
///
/// - `packet`: the packet.
pub(super) fn destination(packet: &[u8]) -> Option<IpAddr> {
    match packet.first()? >> 4 {
        4 => bytes(packet, 16).map(|address| Ipv4Addr::from_octets(address).into()),
        6 => bytes(packet, 24).map(|address| Ipv6Addr::from_octets(address).into()),
        _ => None,
    }
}

/// Makes the header of an IP packet for the program.
///
/// - `receivers`: the computers that get the packet.
/// - `to`: the address in the packet.
/// - `packet`: the packet. It contains the address.
pub(super) fn ip_header(receivers: Receivers, to: IpAddr, packet: &[u8]) -> [u8; HEADER] {
    const UDP: u8 = 17;
    /// The flag for an IPv6 packet.
    const IPV6: u8 = 0x80;
    let mut header = [0; HEADER];
    header[0] = IP;
    header[1] = match receivers {
        Receivers::None => 0,
        Receivers::Group => 4,
        Receivers::All => 5,
        Receivers::One => 6,
    };
    store(&mut header, 8, &(packet.len() as u16).to_be_bytes());
    let protocol = match to {
        IpAddr::V4(to) => {
            store(&mut header, 2, &packet[10..12]);
            store(&mut header, 28, &to.octets());
            packet[9]
        }
        IpAddr::V6(to) => {
            header[1] |= IPV6;
            store(&mut header, 16, &to.octets());
            packet[6]
        }
    };
    header[11] = if protocol == UDP { 0x40 } else { 0 };
    header
}

/// Answers the question of the program which Ethernet address an IPv6 address has. The host
/// does not answer, because it gets no Ethernet frames. The result is `None` if the packet is
/// not such a question.
///
/// - `packet`: the packet of the program.
/// - `address`: the Ethernet address for the answer.
pub(super) fn answer_solicitation(packet: &[u8], address: MacAddress) -> Option<Vec<u8>> {
    /// The protocol ICMPv6, and its types of messages.
    const ICMP: u8 = 58;
    const SOLICITATION: u8 = 135;
    const ADVERTISEMENT: u8 = 136;
    /// The first bytes of the group address that contains the end of an address.
    const GROUP: [u8; 13] = [0xFF, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF];
    /// The length of the answer without its IPv6 header.
    const LENGTH: usize = 32;
    let (header, message) = packet.split_first_chunk::<IPV6_HEADER>()?;
    if header[0] >> 4 != 6 || header[6] != ICMP || *message.first()? != SOLICITATION {
        return None;
    }
    let (from, to) = (&header[8..24], &header[24..]);
    let target: [u8; 16] = bytes(message, 8)?;
    // A question without a sender finds if a different computer has the address.
    if from == [0; 16] || to[..13] != GROUP || to[13..] != target[13..] {
        return None;
    }
    let mut answer = vec![0; IPV6_HEADER + LENGTH];
    let (header, message) = answer.split_at_mut(IPV6_HEADER);
    header[0] = 0x60;
    (header[5], header[6], header[7]) = (LENGTH as u8, ICMP, 0xFF);
    store(header, 8, &target);
    store(header, 24, from);
    message[0] = ADVERTISEMENT;
    // The message answers a question, and replaces the address that the program knows.
    message[4] = 0x60;
    store(message, 8, &target);
    (message[24], message[25]) = (2, 1);
    store(message, 26, &address.0);
    let total = ethernet::sum(&header[8..])
        + ethernet::sum(&[0, ICMP, 0, LENGTH as u8])
        + ethernet::sum(message);
    store(message, 2, &ethernet::checksum(total));
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_describes_the_packet() {
        let header = ethernet_header(Receivers::All, 0x1234);
        assert_eq!(header[..8], [2, 0, 0, 2, 0, 0, 0x12, 0x34]);
        assert_eq!(Output::read(&header), Some((Output::Ethernet, 0x1234)));

        let mut packet = [0; 30];
        (packet[0], packet[9], packet[10], packet[11]) = (0x45, 17, 0xAB, 0xCD);
        packet[16..20].copy_from_slice(&[10, 0, 0, 2]);
        let to = destination(&packet).unwrap();
        let header = ip_header(Receivers::One, to, &packet);
        assert_eq!(header[..12], [1, 6, 0xAB, 0xCD, 0, 0, 0, 0, 0, 30, 0, 0x40]);
        assert_eq!(header[12..28], [0; 16]);
        assert_eq!(header[28..], [10, 0, 0, 2]);
        let output = Output::Ip { is_frame: false, is_ipv6: false };
        assert_eq!(Output::read(&header), Some((output, 30)));

        let mut packet = [0; 40];
        (packet[0], packet[6], packet[24], packet[39]) = (0x60, 6, 0xFF, 1);
        let to = destination(&packet).unwrap();
        assert_eq!(to, "ff00::1".parse::<IpAddr>().unwrap());
        let header = ip_header(Receivers::Group, to, &packet);
        assert_eq!((header[1], header[11], header[16], header[31]), (0x84, 0, 0xFF, 1));
        for packet in [&[] as &[u8], &[0x45; 19], &[0x60; 39], &[0x50; 60]] {
            assert_eq!(destination(packet), None);
        }
        assert_eq!(Output::read(&[3; HEADER]), None);
    }

    #[test]
    fn a_packet_can_have_an_ethernet_header() {
        let frame =
            |protocol: u16| [&[0; 12], &protocol.to_be_bytes()[..], &[1, 2, 3, 4, 5]].concat();
        let ip = |is_ipv6| Output::Ip { is_frame: true, is_ipv6 };
        assert_eq!(ip(false).contents(&frame(0x0800)), Some(&[1, 2, 3, 4, 5][..]));
        assert_eq!(ip(false).contents(&frame(0x0806)), None);
        assert_eq!(ip(true).contents(&frame(0x86DD)), Some(&[1, 2, 3, 4, 5][..]));
        assert_eq!(ip(true).contents(&frame(0x8100)), Some(&[5][..]));
        assert_eq!(ip(true).contents(&[0; 13]), None);
        assert_eq!(Output::Ethernet.contents(&[1]), Some(&[1][..]));
    }

    #[test]
    fn the_card_answers_a_solicitation() {
        let target: Ipv6Addr = "fe80::1:2:3".parse().unwrap();
        let group: Ipv6Addr = "ff02::1:ff02:3".parse().unwrap();
        let sender: Ipv6Addr = "fe80::9".parse().unwrap();
        let question = |sender: Ipv6Addr, group: Ipv6Addr| {
            let header = [0x60, 0, 0, 0, 0, 24, 58, 255];
            let message = [135, 0, 0, 0, 0, 0, 0, 0];
            let (sender, group) = (sender.octets(), group.octets());
            [&header[..], &sender, &group, &message, &target.octets()].concat()
        };
        let mac = MacAddress([2, 0, 0, 0, 0, 7]);
        let answer = answer_solicitation(&question(sender, group), mac).unwrap();
        assert_eq!(answer[..8], [0x60, 0, 0, 0, 0, 32, 58, 255]);
        assert_eq!(answer[8..24], target.octets());
        assert_eq!(answer[24..40], sender.octets());
        assert_eq!((answer[40], answer[44]), (136, 0x60));
        assert_eq!(answer[48..64], target.octets());
        assert_eq!(answer[64..], [2, 1, 2, 0, 0, 0, 0, 7]);
        // The sum of all data that include the checksum has only ones.
        let total = ethernet::sum(&answer[8..]) + ethernet::sum(&[0, 58, 0, 32]);
        assert_eq!(ethernet::checksum(total), [0, 0]);
        for incorrect in [question(Ipv6Addr::UNSPECIFIED, group), question(sender, sender)] {
            assert!(answer_solicitation(&incorrect, mac).is_none());
        }
        assert!(answer_solicitation(&[0x60; 47], mac).is_none());
    }
}
