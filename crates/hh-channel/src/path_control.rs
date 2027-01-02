// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The path management control word: the part of a subchannel that the program can change.

use crate::control_unit::ChannelPath;
use crate::flags::flags;

flags! {
    /// The flags of the path management control word.
    pub struct PathFlags(u16) {
        /// The device has data queues.
        QUEUES = 0x8000;
        /// The interruption subclass.
        SUBCLASS = 0x3800;
        /// The measurement block has an address of its own.
        ALTERNATE_BLOCK = 0x0100;
        /// The channel can use the subchannel.
        ENABLED = 0x0080;
        /// Both bits of the limit mode.
        LIMIT = 0x0060;
        /// Data addresses must not be below the address limit.
        LIMIT_LOW = 0x0020;
        /// Data addresses must be below the address limit.
        LIMIT_HIGH = 0x0040;
        /// Both bits of the measurement mode.
        MEASUREMENT = 0x0018;
        /// The channel updates the measurement block.
        MEASUREMENT_BLOCK = 0x0010;
        /// The device uses more than one channel path.
        MULTIPATH = 0x0004;
        /// The channel can measure times.
        TIMING = 0x0002;
        /// The subchannel has a device.
        VALID = 0x0001;
    }
}

impl PathFlags {
    /// The bits that `MODIFY SUBCHANNEL` can change.
    const CHANGEABLE: Self = Self(
        Self::SUBCLASS.0
            | Self::ALTERNATE_BLOCK.0
            | Self::ENABLED.0
            | Self::LIMIT.0
            | Self::MEASUREMENT.0
            | Self::MULTIPATH.0,
    );
}

/// The path management control word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathControl {
    /// The parameter that the program gets with an interruption.
    pub parameter: u32,
    /// The options.
    pub flags: PathFlags,
    /// The device number.
    pub device: u16,
    /// The channel paths that the program permits.
    pub logical_paths: u8,
    /// The channel paths that were not operational.
    pub failed_paths: u8,
    /// The channel path that the channel used last.
    pub last_path: u8,
    /// The channel paths that the device has.
    pub installed_paths: u8,
    /// The index of the measurement block.
    pub measurement_index: u16,
    /// The channel paths that are operational.
    pub operational_paths: u8,
    /// The channel paths that the system can use.
    pub available_paths: u8,
    /// The identifiers of the channel paths.
    pub path_identifiers: [u8; 8],
    /// The zone for interpretive execution.
    pub zone: u8,
    /// The guest interruption subclass and the type of the subchannel.
    pub guest_flags: u8,
    /// A byte that the channel does not use.
    pub reserved: u8,
    /// See [`PathControl::CONCURRENT_SENSE`].
    pub options: u8,
}

impl PathControl {
    /// The number of bytes in the word.
    pub const SIZE: usize = 28;
    /// The option to put sense data in the interruption response block.
    pub const CONCURRENT_SENSE: u8 = 0x01;
    /// The guest interruption subclass in `guest_flags`.
    const GUEST_SUBCLASS: u8 = 0x07;

    /// Makes the word for a device with one channel path.
    ///
    /// - `device`: the device number.
    /// - `path`: the channel path.
    /// - `has_queues`: the device has data queues.
    pub(crate) fn new(device: u16, path: ChannelPath, has_queues: bool) -> Self {
        let mut path_identifiers = [0; 8];
        path_identifiers[0] = path.identifier.unwrap_or(device.to_be_bytes()[0]);
        let queues = if has_queues { PathFlags::QUEUES } else { PathFlags::default() };
        Self {
            flags: PathFlags::VALID | queues,
            device,
            logical_paths: 0x80,
            installed_paths: 0x80,
            operational_paths: 0xFF,
            available_paths: 0x80,
            path_identifiers,
            ..Self::default()
        }
    }

    /// Makes a word from the bytes in guest storage.
    ///
    /// - `bytes`: the word.
    pub fn from_bytes(bytes: &[u8; Self::SIZE]) -> Self {
        let half = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        let mut path_identifiers = [0; 8];
        path_identifiers.copy_from_slice(&bytes[16..24]);
        Self {
            parameter: u32::from(half(0)) << 16 | u32::from(half(2)),
            flags: PathFlags(half(4)),
            device: half(6),
            logical_paths: bytes[8],
            failed_paths: bytes[9],
            last_path: bytes[10],
            installed_paths: bytes[11],
            measurement_index: half(12),
            operational_paths: bytes[14],
            available_paths: bytes[15],
            path_identifiers,
            zone: bytes[24],
            guest_flags: bytes[25],
            reserved: bytes[26],
            options: bytes[27],
        }
    }

    /// Returns the word as the guest sees it.
    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..4].copy_from_slice(&self.parameter.to_be_bytes());
        bytes[4..6].copy_from_slice(&self.flags.0.to_be_bytes());
        bytes[6..8].copy_from_slice(&self.device.to_be_bytes());
        bytes[8] = self.logical_paths;
        bytes[9] = self.failed_paths;
        bytes[10] = self.last_path;
        bytes[11] = self.installed_paths;
        bytes[12..14].copy_from_slice(&self.measurement_index.to_be_bytes());
        bytes[14] = self.operational_paths;
        bytes[15] = self.available_paths;
        bytes[16..24].copy_from_slice(&self.path_identifiers);
        bytes[24..].copy_from_slice(&[self.zone, self.guest_flags, self.reserved, self.options]);
        bytes
    }

    /// Returns true if `MODIFY SUBCHANNEL` can use the word. This channel subsystem has no
    /// zones and no functions for the guest of a guest.
    pub fn is_permitted(&self) -> bool {
        const RESERVED: PathFlags = PathFlags(0x4600 | PathFlags::ALTERNATE_BLOCK.0);
        !self.flags.intersects(RESERVED)
            && !self.flags.contains(PathFlags::LIMIT)
            && (self.zone, self.reserved) == (0, 0)
            && self.guest_flags & Self::GUEST_SUBCLASS == 0
            && self.options & !Self::CONCURRENT_SENSE == 0
    }

    /// Returns the interruption subclass.
    pub(crate) fn subclass(&self) -> u8 {
        ((self.flags & PathFlags::SUBCLASS).0 >> 11) as u8
    }

    /// Returns true if the subchannel has a device and the program enabled it.
    pub(crate) fn is_enabled(&self) -> bool {
        self.flags.contains(PathFlags::VALID | PathFlags::ENABLED)
    }

    /// Replaces the fields that `MODIFY SUBCHANNEL` can change.
    ///
    /// - `new`: the operand of the instruction.
    pub(crate) fn modify(&mut self, new: &Self) {
        let flags = self.flags.without(PathFlags::CHANGEABLE) | new.flags & PathFlags::CHANGEABLE;
        let guest_flags =
            self.guest_flags & !Self::GUEST_SUBCLASS | new.guest_flags & Self::GUEST_SUBCLASS;
        *self = Self {
            parameter: new.parameter,
            flags,
            logical_paths: new.logical_paths,
            measurement_index: new.measurement_index,
            operational_paths: new.operational_paths,
            zone: new.zone,
            guest_flags,
            reserved: new.reserved,
            options: new.options,
            ..*self
        };
    }

    /// Sets the fields that the program can change to their initial values.
    pub(crate) fn reset(&mut self) {
        let initial = Self { logical_paths: 0x80, operational_paths: 0xFF, ..Self::default() };
        self.modify(&initial);
        (self.failed_paths, self.last_path) = (0, 0);
    }
}
