// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The operation request block: the operand of `START SUBCHANNEL`.

use crate::flags::flags;

flags! {
    /// The second word of the operation request block.
    pub struct RequestFlags(u32) {
        /// The storage key for all accesses of the channel program.
        KEY = 0xF000_0000;
        /// The channel program can suspend itself.
        SUSPEND = 0x0800_0000;
        /// The commands have format 1, which has 31-bit addresses.
        FORMAT_1 = 0x0080_0000;
        /// The channel can fetch commands before it uses them.
        PREFETCH = 0x0040_0000;
        /// The channel must cause an interruption when it starts the first command.
        INITIAL_STATUS = 0x0020_0000;
        /// The address limit applies.
        ADDRESS_LIMIT = 0x0010_0000;
        /// A suspended channel program does not cause an interruption.
        QUIET_SUSPEND = 0x0008_0000;
        /// The channel program is a transport command.
        TRANSPORT = 0x0004_0000;
        /// The indirect address words have 64 bits.
        LONG_ADDRESSES = 0x0002_0000;
        /// A 64-bit indirect address word is for 2K bytes, not 4K bytes.
        LONG_ADDRESSES_2K = 0x0001_0000;
        /// The channel paths that the channel can use.
        PATHS = 0x0000_FF00;
        /// A command without data does not cause an incorrect length.
        QUIET_LENGTH = 0x0000_0080;
        /// The commands can use modified indirect address words.
        MODIFIED_ADDRESSES = 0x0000_0040;
        /// The bits that must be zero.
        RESERVED = 0x0000_003E;
        /// The block has 32 bytes, not 12.
        EXTENDED = 0x0000_0001;
    }
}

/// The operation request block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The parameter that the program gets back with the interruption.
    pub parameter: u32,
    /// The options.
    pub flags: RequestFlags,
    /// The absolute address of the first command.
    pub program: u32,
    /// The priority in the queue of the channel subsystem.
    pub priority: u8,
    /// The priority in the queue of the control unit.
    pub unit_priority: u8,
}

impl Request {
    /// The number of bytes that the program supplies.
    pub const SIZE: usize = 32;

    /// Makes a request from the bytes in guest storage.
    ///
    /// - `bytes`: the operation request block.
    pub fn from_bytes(bytes: &[u8; Self::SIZE]) -> Self {
        let word = |index: usize| {
            let at = 4 * index;
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let flags = RequestFlags(word(1));
        let is_extended = flags.contains(RequestFlags::EXTENDED);
        let [priority, unit_priority] = if is_extended { [bytes[12], bytes[14]] } else { [0; 2] };
        Self { parameter: word(0), flags, program: word(2), priority, unit_priority }
    }

    /// Returns the channel paths that the channel can use.
    pub(crate) fn paths(&self) -> u8 {
        (self.flags & RequestFlags::PATHS).0.to_be_bytes()[2]
    }

    /// Returns the storage key, in the high four bits of the byte.
    pub(crate) fn key(&self) -> u8 {
        (self.flags & RequestFlags::KEY).0.to_be_bytes()[0]
    }
}
