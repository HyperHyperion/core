// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// QETH.H       (C) Copyright Jan Jaeger,   2010-2012
// Translated to Rust from qeth.c and qeth.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The addresses of the program on the network.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};

use crate::network::ethernet::MacAddress;

/// The largest number of addresses of each type.
const LIMIT: usize = 32;

/// An address for which the program wants data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Address {
    /// The Ethernet address of the program.
    Ethernet(MacAddress),
    /// The Ethernet address of a group of computers.
    Group(MacAddress),
    /// An IP address of the program.
    Ip(IpAddr),
}

impl Address {
    /// Returns true if two addresses are in the same table of the card.
    ///
    /// - `other`: the other address.
    fn is_same_type(&self, other: &Self) -> bool {
        let class = |address: &Self| match address {
            Self::Ethernet(_) | Self::Group(_) => 0,
            Self::Ip(IpAddr::V4(_)) => 4,
            Self::Ip(IpAddr::V6(_)) => 6,
        };
        class(self) == class(other)
    }
}

/// The reason why the card does not accept an address.
#[derive(Debug)]
pub(super) enum Refusal {
    /// The card has the address already.
    Known,
    /// The table is full.
    Full,
    /// The host cannot send data to the address.
    Host,
}

/// The computers that get a packet or a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Receivers {
    /// The packet has no address.
    None,
    /// The program.
    One,
    /// A group of computers.
    Group,
    /// All computers.
    All,
}

/// The addresses that the program registered.
#[derive(Default)]
pub(super) struct Addresses {
    known: HashSet<Address>,
    /// The program wants all frames.
    pub(super) accepts_all: bool,
}

impl Addresses {
    /// Adds an address.
    ///
    /// - `address`: the address.
    pub(super) fn add(&mut self, address: Address) -> Result<(), Refusal> {
        if self.known.contains(&address) {
            return Err(Refusal::Known);
        }
        if self.known.iter().filter(|other| address.is_same_type(other)).count() == LIMIT {
            return Err(Refusal::Full);
        }
        self.known.insert(address);
        Ok(())
    }

    /// Removes an address. It returns false if the card did not have the address.
    ///
    /// - `address`: the address.
    pub(super) fn remove(&mut self, address: Address) -> bool {
        self.known.remove(&address)
    }

    /// Returns which computers get a frame, or `None` if the program does not get it.
    ///
    /// - `to`: the address in the frame.
    pub(super) fn find_ethernet(&self, to: MacAddress) -> Option<Receivers> {
        if to == MacAddress([0xFF; 6]) {
            Some(Receivers::All)
        } else if self.known.contains(&Address::Ethernet(to)) {
            Some(Receivers::One)
        } else if self.known.contains(&Address::Group(to)) {
            Some(Receivers::Group)
        } else {
            let is_group = to.0[0] & 1 != 0;
            let receivers = if is_group { Receivers::Group } else { Receivers::One };
            self.accepts_all.then_some(receivers)
        }
    }

    /// Returns which computers get an IP packet, or `None` if the program does not get it.
    ///
    /// - `to`: the address in the packet.
    /// - `networks`: the addresses of the host, with the prefix lengths of their networks.
    pub(super) fn find_ip(&self, to: IpAddr, networks: &[(IpAddr, u8)]) -> Option<Receivers> {
        let is_for_all = |to: Ipv4Addr| {
            let is_last = |&(address, prefix): &(IpAddr, u8)| match address {
                // Networks with less than four addresses have no address for all computers.
                IpAddr::V4(address) if prefix < 31 => {
                    address.to_bits() | (u32::MAX >> prefix) == to.to_bits()
                }
                _ => false,
            };
            to.is_broadcast() || networks.iter().any(is_last)
        };
        if to.is_unspecified() {
            return Some(Receivers::None);
        }
        if to.is_multicast() {
            return Some(Receivers::Group);
        }
        if self.known.contains(&Address::Ip(to)) {
            return Some(Receivers::One);
        }
        matches!(to, IpAddr::V4(to) if is_for_all(to)).then_some(Receivers::All)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_table_has_a_limit() {
        let mut addresses = Addresses::default();
        let mac = |last| MacAddress([2, 0, 0, 0, 0, last]);
        for last in 0..LIMIT as u8 {
            let address = if last < 9 { Address::Ethernet } else { Address::Group }(mac(last));
            addresses.add(address).unwrap();
        }
        assert!(matches!(addresses.add(Address::Group(mac(99))), Err(Refusal::Full)));
        assert!(matches!(addresses.add(Address::Ethernet(mac(1))), Err(Refusal::Known)));
        addresses.add(Address::Ip([10, 0, 0, 1].into())).unwrap();
        assert!(addresses.remove(Address::Group(mac(20))));
        assert!(!addresses.remove(Address::Group(mac(20))));
        addresses.add(Address::Group(mac(99))).unwrap();
    }

    #[test]
    fn the_addresses_select_the_data() {
        let mut addresses = Addresses::default();
        let (own, group) = (MacAddress([2, 0, 0, 0, 0, 1]), MacAddress([1, 0, 0x5E, 0, 0, 1]));
        addresses.add(Address::Ethernet(own)).unwrap();
        addresses.add(Address::Group(group)).unwrap();
        let other = MacAddress([2, 0, 0, 0, 0, 2]);
        assert_eq!(addresses.find_ethernet(own), Some(Receivers::One));
        assert_eq!(addresses.find_ethernet(group), Some(Receivers::Group));
        assert_eq!(addresses.find_ethernet(MacAddress([0xFF; 6])), Some(Receivers::All));
        assert_eq!(addresses.find_ethernet(other), None);
        addresses.accepts_all = true;
        assert_eq!(addresses.find_ethernet(other), Some(Receivers::One));
        assert_eq!(addresses.find_ethernet(group.next()), Some(Receivers::Group));

        for own in ["10.0.0.2", "fe80::1"] {
            addresses.add(Address::Ip(own.parse().unwrap())).unwrap();
        }
        let networks = [("10.0.0.1".parse().unwrap(), 24), ("10.9.0.1".parse().unwrap(), 31)];
        for (to, expected) in [
            ("10.0.0.2", Some(Receivers::One)),
            ("10.0.0.3", None),
            ("10.0.0.255", Some(Receivers::All)),
            ("255.255.255.255", Some(Receivers::All)),
            ("10.9.0.1", None),
            ("224.0.0.1", Some(Receivers::Group)),
            ("0.0.0.0", Some(Receivers::None)),
            ("fe80::1", Some(Receivers::One)),
            ("fe80::2", None),
            ("ff02::1", Some(Receivers::Group)),
        ] {
            assert_eq!(addresses.find_ip(to.parse().unwrap(), &networks), expected, "{to}");
        }
    }
}
