// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h and channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The status that a subchannel gives to the program.

use crate::flags::flags;
use crate::request::RequestFlags;

flags! {
    /// The status byte of a device.
    pub struct UnitStatus(u8) {
        /// The device asks for attention.
        ATTENTION = 0x80;
        /// The channel must skip the next command.
        MODIFIER = 0x40;
        /// The control unit is no longer busy.
        CONTROL_UNIT_END = 0x20;
        /// The device is busy.
        BUSY = 0x10;
        /// The device no longer needs the channel.
        CHANNEL_END = 0x08;
        /// The device completed the command.
        DEVICE_END = 0x04;
        /// The sense data contain more information.
        UNIT_CHECK = 0x02;
        /// The device found a condition such as the end of a file.
        UNIT_EXCEPTION = 0x01;
    }
}

impl UnitStatus {
    /// The command is complete, with no unusual condition.
    pub const COMPLETE: Self = Self(Self::CHANNEL_END.0 | Self::DEVICE_END.0);
    /// The command is complete, and the sense data tell why it was not successful.
    pub const FAILED: Self = Self(Self::COMPLETE.0 | Self::UNIT_CHECK.0);
    /// The channel must do the same command again.
    pub const RETRY: Self = Self(Self::FAILED.0 | Self::MODIFIER.0);
}

flags! {
    /// The status byte of the channel.
    pub struct ChannelStatus(u8) {
        /// A command asked for an interruption.
        PROGRAM_CONTROLLED = 0x80;
        /// The data do not have the length that the command gives.
        INCORRECT_LENGTH = 0x40;
        /// The channel program is not correct.
        PROGRAM_CHECK = 0x20;
        /// The storage key does not permit an access.
        PROTECTION_CHECK = 0x10;
        /// The channel could not move data.
        DATA_CHECK = 0x08;
        /// The channel has an error.
        CONTROL_CHECK = 0x04;
        /// The connection to the device has an error.
        INTERFACE_CHECK = 0x02;
        /// The channel lost data between two parts of a data chain.
        CHAINING_CHECK = 0x01;
    }
}

impl ChannelStatus {
    /// The errors for which the channel stores a subchannel logout.
    pub(crate) const LOGOUT: Self =
        Self(Self::DATA_CHECK.0 | Self::CONTROL_CHECK.0 | Self::INTERFACE_CHECK.0);
}

flags! {
    /// The first word of the subchannel status word.
    pub struct StatusFlags(u32) {
        /// The bits that are the same as in the operation request block.
        REQUEST = 0xF8F8_0000;
        /// The extended status word contains a logout.
        LOGOUT = 0x0400_0000;
        /// The channel started the first command (zero condition code).
        INITIAL_STATUS = 0x0004_0000;
        /// The extended control word contains information.
        EXTENDED_CONTROL = 0x0002_0000;
        /// A channel path is not operational.
        PATH_NOT_OPERATIONAL = 0x0001_0000;
        /// The queues of a network device are active.
        QUEUES_ACTIVE = 0x0000_8000;
        /// All function bits.
        FUNCTIONS = 0x0000_7000;
        /// The start function was requested.
        START = 0x0000_4000;
        /// The halt function was requested.
        HALT = 0x0000_2000;
        /// The clear function was requested.
        CLEAR = 0x0000_1000;
        /// All activity bits that tell about a function in progress.
        PENDING_FUNCTIONS = 0x0000_0F00;
        /// The resume function is in progress.
        RESUME_PENDING = 0x0000_0800;
        /// The start function is in progress.
        START_PENDING = 0x0000_0400;
        /// The halt function is in progress.
        HALT_PENDING = 0x0000_0200;
        /// The clear function is in progress.
        CLEAR_PENDING = 0x0000_0100;
        /// The subchannel and the device run a channel program.
        ACTIVE = 0x0000_00C0;
        /// The subchannel runs a channel program.
        SUBCHANNEL_ACTIVE = 0x0000_0080;
        /// The device does a command.
        DEVICE_ACTIVE = 0x0000_0040;
        /// The channel program is suspended.
        SUSPENDED = 0x0000_0020;
        /// All bits that tell why a status is pending.
        CONTROL = 0x0000_001F;
        /// The status is unusual.
        ALERT = 0x0000_0010;
        /// The channel program continues.
        INTERMEDIATE = 0x0000_0008;
        /// The channel program ended.
        PRIMARY = 0x0000_0004;
        /// The device completed the operation.
        SECONDARY = 0x0000_0002;
        /// The program must test the subchannel.
        PENDING = 0x0000_0001;
    }
}

impl StatusFlags {
    /// The reasons for a pending status other than intermediate status.
    pub(crate) const ENDED: Self = Self(Self::ALERT.0 | Self::PRIMARY.0 | Self::SECONDARY.0);
}

/// The number of bytes in the subchannel status word.
const STATUS_WORD_SIZE: usize = 12;

/// The subchannel status word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusWord {
    /// The state of the subchannel.
    pub flags: StatusFlags,
    /// The address after the last command that the channel used.
    pub address: u32,
    /// The status of the device.
    pub unit: UnitStatus,
    /// The status of the channel.
    pub channel: ChannelStatus,
    /// The number of bytes that the last command did not use.
    pub count: u16,
}

impl StatusWord {
    /// Makes the status word at the start of a channel program.
    ///
    /// - `request`: the flags of the operation request block.
    pub(crate) fn new(request: RequestFlags) -> Self {
        let active = StatusFlags::SUBCHANNEL_ACTIVE | StatusFlags::INTERMEDIATE;
        let flags = StatusFlags(request.0) & StatusFlags::REQUEST | active;
        Self { flags, ..Self::default() }
    }

    /// Returns true if the program must test the subchannel.
    pub(crate) fn is_pending(&self) -> bool {
        self.flags.contains(StatusFlags::PENDING)
    }

    /// Returns the word as the guest sees it.
    pub fn to_bytes(self) -> [u8; STATUS_WORD_SIZE] {
        let mut bytes = [0; STATUS_WORD_SIZE];
        bytes[..4].copy_from_slice(&self.flags.0.to_be_bytes());
        bytes[4..8].copy_from_slice(&self.address.to_be_bytes());
        bytes[8] = self.unit.0;
        bytes[9] = self.channel.0;
        bytes[10..].copy_from_slice(&self.count.to_be_bytes());
        bytes
    }

    /// Returns the channel status word of S/370. Its first byte contains the access key.
    pub fn to_channel_status(self) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&self.to_bytes()[4..]);
        bytes[0] = self.flags.0.to_be_bytes()[0];
        bytes
    }

    /// Sets the bits to zero that `TEST SUBCHANNEL` clears. It returns true if a status was
    /// pending.
    pub(crate) fn acknowledge(&mut self) -> bool {
        let flags = &mut self.flags;
        if !flags.contains(StatusFlags::PENDING) {
            return false;
        }
        if flags.contains(StatusFlags::INTERMEDIATE) {
            flags.remove(StatusFlags::INITIAL_STATUS);
            if flags.contains(StatusFlags::SUSPENDED) {
                flags.remove(StatusFlags::RESUME_PENDING | StatusFlags::PATH_NOT_OPERATIONAL);
            }
        } else {
            flags.remove(StatusFlags::SUSPENDED | StatusFlags::PENDING_FUNCTIONS);
            flags.remove(StatusFlags::FUNCTIONS | StatusFlags::PATH_NOT_OPERATIONAL);
            flags.remove(StatusFlags::QUEUES_ACTIVE);
        }
        flags.remove(StatusFlags::CONTROL);
        true
    }
}

/// The interruption response block: all that `TEST SUBCHANNEL` tells the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    /// The subchannel status word.
    pub status: StatusWord,
    /// The extended status word.
    pub extended_status: [u8; 20],
    /// The extended control word. It can contain sense data.
    pub extended_control: [u8; 32],
}

/// The mask of the only channel path that a device has.
pub(crate) const PATH: u8 = 0x80;

impl Response {
    /// The number of bytes in the block.
    pub const SIZE: usize = STATUS_WORD_SIZE + 20 + 32;

    /// Makes a block with no extended information.
    ///
    /// - `status`: the subchannel status word.
    pub(crate) fn new(status: StatusWord) -> Self {
        let mut extended_status = [0; 20];
        extended_status[1] = PATH;
        Self { status, extended_status, extended_control: [0; 32] }
    }

    /// Adds a subchannel logout.
    ///
    /// - `access`: the storage access: 1 for read, 2 for write, 3 for read backward, or 0.
    pub(crate) fn add_logout(&mut self, access: u8) {
        // The path, the termination code, the sequence code and the device status are valid.
        self.extended_status[2] = 0x78 | access;
        // The operation ended normally, and the last sequence code is 5.
        self.extended_status[3] = 0x45;
    }

    /// Adds sense data to the extended control word.
    ///
    /// - `sense`: the sense data.
    pub(crate) fn add_sense(&mut self, sense: &[u8]) {
        let length = sense.len().min(self.extended_control.len());
        self.status.flags |= StatusFlags::EXTENDED_CONTROL;
        self.extended_status[4] |= 1;
        self.extended_status[5] = length as u8;
        self.extended_control[..length].copy_from_slice(&sense[..length]);
    }

    /// Returns the block as the guest sees it.
    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        let (status, extended) = bytes.split_at_mut(STATUS_WORD_SIZE);
        let (extended_status, extended_control) = extended.split_at_mut(20);
        status.copy_from_slice(&self.status.to_bytes());
        extended_status.copy_from_slice(&self.extended_status);
        extended_control.copy_from_slice(&self.extended_control);
        bytes
    }
}
