// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The errors of a disk, and the sense data that tell the program about them.

use hh_channel::Sense;
use hh_devices::disk::DiskError;

use super::position::Position;
use super::properties::Properties;

/// The value of byte 27: the first 24 bytes have the format that old programs know.
const COMPATIBLE: u8 = 0x80;
/// Byte 7 for an error in the data of a track.
const DATA_CHECK_FORMATS: [u8; 2] = [0x40, 0x50];

/// The reason why the control unit ended a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fault {
    /// The first two sense bytes.
    first: [u8; 2],
    /// The format of the sense data, and the number of the message.
    message: u8,
}

/// The bits of the second sense byte.
mod second {
    pub(super) const INVALID_TRACK: u8 = 0x40;
    pub(super) const END_OF_CYLINDER: u8 = 0x20;
    pub(super) const NO_RECORD: u8 = 0x08;
    pub(super) const FILE_PROTECTED: u8 = 0x04;
    pub(super) const WRITE_INHIBITED: u8 = 0x02;
    /// The error occurred after the first part of a record that uses more than one track.
    pub(super) const IMPRECISE: u8 = 0x01;
}

impl Fault {
    /// There is no error.
    pub(super) const NONE: Self = Self { first: [0, 0], message: 0 };
    /// The control unit or the disk does not have the command.
    pub(super) const COMMAND: Self = Self::reject(0x01);
    /// The command is not permitted after the commands before it.
    pub(super) const SEQUENCE: Self = Self::reject(0x02);
    /// The command does not have sufficient data.
    pub(super) const TOO_SHORT: Self = Self::reject(0x03);
    /// The data of the command are not correct.
    pub(super) const PARAMETER: Self = Self::reject(0x04);
    /// The file mask does not permit diagnostic commands.
    pub(super) const DIAGNOSTIC: Self = Self::reject(0x05);
    /// The program asked the control unit to reject the next diagnostic command.
    pub(super) const INTERCEPTED: Self = Self::reject(0x0F);
    /// The program did not select a track before the command.
    pub(super) const NO_TRACK: Self = Self::reject(0x22);
    /// The channel program ended before the last command of a locate record domain.
    pub(super) const INCOMPLETE: Self =
        Self { first: [Sense::COMMAND_REJECT | Sense::OPERATION_CHECK, 0], message: 0 };
    /// The track does not have the record.
    pub(super) const NO_RECORD: Self = Self::condition(second::NO_RECORD);
    /// The format of the track is not correct, or the track is too short.
    pub(super) const INVALID_TRACK: Self = Self::condition(second::INVALID_TRACK);
    /// The extent or the file mask does not permit the operation.
    pub(super) const PROTECTED: Self = Self::condition(second::FILE_PROTECTED);
    /// The cylinder has no more tracks.
    pub(super) const END_OF_CYLINDER: Self = Self::condition(second::END_OF_CYLINDER);
    /// The host or the disk image has an error.
    pub(super) const EQUIPMENT: Self = Self { first: [Sense::EQUIPMENT_CHECK, 0], message: 0x10 };
    /// The disk is read-only.
    pub(super) const READ_ONLY: Self =
        Self { first: [Sense::EQUIPMENT_CHECK, second::WRITE_INHIBITED], message: 0x10 };
    /// A locate command announced a write operation for a disk that is read-only.
    pub(super) const READ_ONLY_DOMAIN: Self = Self { message: 0x04, ..Self::READ_ONLY };

    /// Makes an error for a command that the control unit rejects.
    ///
    /// - `message`: the format and the number of the message.
    const fn reject(message: u8) -> Self {
        Self { first: [Sense::COMMAND_REJECT, 0], message }
    }

    /// Makes an error for a condition that the control unit found on the disk.
    ///
    /// - `second`: the second sense byte.
    const fn condition(second: u8) -> Self {
        Self { first: [0, second], message: 0 }
    }

    /// Adds the information that the error occurred in the middle of a record.
    ///
    /// - `is_imprecise`: if this is false, the result is the same error.
    pub(super) fn imprecise(mut self, is_imprecise: bool) -> Self {
        if is_imprecise {
            self.first[1] |= second::IMPRECISE;
        }
        self
    }

    /// Writes the sense data.
    ///
    /// - `sense`: the sense data to replace.
    /// - `properties`: the properties of the disk.
    /// - `position`: the position of the heads.
    /// - `operation`: the code of the operation, for an imprecise error.
    pub(super) fn write(
        self,
        sense: &mut Sense,
        properties: &Properties,
        position: &Position,
        operation: u8,
    ) {
        let family = properties.disk_type.family.device_type;
        let model = properties.disk_type.model.model;
        let unit = properties.device_number() as u8;
        let mut bytes = [0; 32];
        bytes[..2].copy_from_slice(&self.first);
        if self.first[1] & second::IMPRECISE != 0 {
            bytes[3] = operation;
        }
        // The old disks have a different byte 3: the disk is online, and the end of a cylinder.
        let end_of_cylinder = (self.first[1] & second::END_OF_CYLINDER) >> 3;
        match family {
            0x2305 | 0x2314 => bytes[3] = 0x40 | end_of_cylinder,
            0x2311 => bytes[3] = 0xC8 | end_of_cylinder,
            0x3340 => bytes[2] = 0x80 | model,
            _ => {}
        }
        bytes[4] = match family {
            0x3330 => (unit & 7) | ((!unit & 7) << 3),
            0x3340 | 0x3350 => 0x80 >> (unit & 7),
            0x3375 => unit & 0x07,
            0x3380 => unit & 0x0F,
            _ => 0,
        };
        let (cylinder, head) = (position.cylinder, position.head);
        let [_, _, c0, c1] = cylinder.to_be_bytes();
        if properties.cylinders > 0xFFF {
            bytes[5..7].fill(0xFF);
        } else if !matches!(family, 0x2305 | 0x2311 | 0x2314) {
            // Byte 6 has the high bits of the cylinder, at a position that depends on the type.
            let shift = match (family, model) {
                (0x3330, 0x01) | (0x3375, _) => 6,
                (0x3330 | 0x3340 | 0x3350, _) => 5,
                _ => 4,
            };
            bytes[5] = c1;
            bytes[6] = (c0 << shift) | (head as u8 & 0x1F);
        }
        bytes[7] = self.message;
        if DATA_CHECK_FORMATS.contains(&(self.message & 0xF0)) {
            bytes[8..13].copy_from_slice(&[c0, c1, 0, head as u8, position.count.record]);
        }
        bytes[27] = COMPATIBLE;
        bytes[29..32].copy_from_slice(&[c0, c1, head as u8]);
        let sense = sense.bytes_mut();
        let length = sense.len();
        sense.copy_from_slice(&bytes[..length]);
    }
}

impl From<DiskError> for Fault {
    fn from(error: DiskError) -> Self {
        match error {
            DiskError::NoTrack => Self::PARAMETER,
            DiskError::InvalidTrack => Self::INVALID_TRACK,
            DiskError::ReadOnly => Self::READ_ONLY,
            DiskError::Host(_) => Self::EQUIPMENT,
        }
    }
}
