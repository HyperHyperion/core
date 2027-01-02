// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands of the program to a LAN adapter, and the replies.
//!
//! The positions in this module do not include the header that each frame has in a block.

use crate::network::ethernet::MacAddress;

/// The length of the part that all commands have.
const COMMON: usize = 8;
/// The position of the result in a reply.
const RESULT: usize = 4;
/// The position of the type of the network, which is before the number of the port.
const NETWORK_TYPE: usize = 6;
/// The position of the parameters.
const PARAMETERS: usize = 8;
/// The position of the address in the statistics.
const MAC: usize = 18;
/// The position of the list of groups.
const GROUP_LIST: usize = 16;
/// The length of a group in the list: an IP address, an Ethernet address, and two other bytes.
const GROUP: usize = 12;

/// The functions of an adapter that help the program with the Internet Protocol.
mod assist {
    /// The adapter examines the checksums of the packets from the network.
    pub const CHECKSUMS_IN: u16 = 0x0002;
    /// The adapter calculates the checksums of the packets to the network.
    pub const CHECKSUMS_OUT: u16 = 0x0004;
    /// The adapter gives only the frames of the selected groups to the program.
    pub const GROUPS: u16 = 0x0040;
}

/// What a command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Code {
    /// Starts to use the adapter.
    Startup,
    /// Stops to use the adapter.
    Shutdown,
    /// Starts the network. The program then gets frames.
    StartNetwork,
    /// Stops the network.
    StopNetwork,
    /// Gets the functions for the Internet Protocol.
    QueryAssists,
    /// Gets the address and the statistics of the adapter.
    Statistics,
    /// Selects groups of computers.
    JoinGroups,
    /// Removes groups of computers.
    LeaveGroups,
    /// A command that has no function here. The reply tells that it is complete.
    Other,
}

impl Code {
    /// Returns the length of the longest reply, without the header.
    fn reply_length(self) -> usize {
        match self {
            Self::Startup | Self::StartNetwork => 20,
            Self::Statistics => 60,
            Self::JoinGroups | Self::LeaveGroups => GROUP_LIST + super::GROUPS * GROUP + 4,
            Self::Shutdown | Self::StopNetwork | Self::QueryAssists | Self::Other => 16,
        }
    }
}

/// A command.
#[derive(Clone, Copy)]
pub(super) struct Command<'a>(&'a [u8]);

impl<'a> Command<'a> {
    /// Examines a command. The result is `None` if it is too short.
    ///
    /// - `data`: the command, without the header of the frame.
    pub(super) fn new(data: &'a [u8]) -> Option<Self> {
        (data.len() >= COMMON).then_some(Self(data))
    }

    /// Returns the function.
    pub(super) fn code(self) -> Code {
        match self.0[0] {
            0x01 => Code::StartNetwork,
            0x02 => Code::StopNetwork,
            0x04 => Code::Statistics,
            0x07 => Code::Startup,
            0x08 => Code::Shutdown,
            0xB2 => Code::QueryAssists,
            0xB4 => Code::JoinGroups,
            0xB5 => Code::LeaveGroups,
            _ => Code::Other,
        }
    }

    /// Returns true if the command is not from the program, but from a computer on the network.
    /// The adapter ignores such a command.
    pub(super) fn is_from_network(self) -> bool {
        self.0[1] == 1
    }

    /// Reads a parameter. It is zero if the command does not have it.
    ///
    /// - `at`: the position.
    fn number(self, at: usize) -> usize {
        self.0
            .get(at..)
            .and_then(<[u8]>::first_chunk)
            .map_or(0, |&it| u16::from_be_bytes(it).into())
    }

    /// Returns the number of bytes in the longest block that the program can read.
    pub(super) fn longest_block(self) -> usize {
        self.number(PARAMETERS)
    }

    /// Returns the addresses of the groups in the command.
    pub(super) fn groups(self) -> impl Iterator<Item = MacAddress> {
        let list = self.0.get(GROUP_LIST..).unwrap_or_default();
        let groups = list.as_chunks::<GROUP>().0.iter().take(self.number(PARAMETERS));
        groups.map(|&[_, _, _, _, a, b, c, d, e, f, ..]| MacAddress([a, b, c, d, e, f]))
    }

    /// Makes the reply, which is a copy of the command with the result zero.
    pub(super) fn reply(self) -> Reply {
        let code = self.code();
        let mut data = self.0[..self.0.len().min(code.reply_length())].to_vec();
        data[RESULT..][..2].fill(0);
        if code == Code::Statistics {
            data.resize(code.reply_length(), 0);
        }
        Reply(data)
    }
}

/// The reply to a command.
pub(super) struct Reply(Vec<u8>);

impl Reply {
    /// Returns the data, without the header of the frame.
    pub(super) fn data(&self) -> &[u8] {
        &self.0
    }

    /// Puts two bytes into the reply if it is sufficiently long.
    ///
    /// - `at`: the position.
    /// - `value`: the two bytes.
    fn put(&mut self, at: usize, value: u16) {
        if let Some(field) = self.0.get_mut(at..at + 2) {
            field.copy_from_slice(&value.to_be_bytes());
        }
    }

    /// Tells that the command failed.
    pub(super) fn fail(&mut self) {
        self.put(RESULT, 0xFFFF);
    }

    /// Tells that the port is an Ethernet port.
    ///
    /// - `port`: the port.
    pub(super) fn set_port(&mut self, port: usize) {
        self.put(NETWORK_TYPE, u16::from_be_bytes([super::ETHERNET, port as u8]));
    }

    /// Tells the functions of the adapter.
    ///
    /// - `groups`: the largest number of groups.
    pub(super) fn set_assists(&mut self, groups: usize) {
        let assists = assist::CHECKSUMS_IN | assist::CHECKSUMS_OUT | assist::GROUPS;
        // The last number is the version of the Internet Protocol.
        for (at, value) in (PARAMETERS..).step_by(2).zip([groups as u16, assists, assists, 4]) {
            self.put(at, value);
        }
    }

    /// Tells the address of the program on the network.
    ///
    /// - `mac`: the address.
    pub(super) fn set_mac(&mut self, mac: MacAddress) {
        self.0[MAC..][..6].copy_from_slice(&mac.0);
    }
}
