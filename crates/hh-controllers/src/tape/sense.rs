// SPDX-License-Identifier: QPL-1.0
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The errors of a tape drive, and the sense data that tell the program about them.

use hh_channel::{Sense, UnitStatus};
use hh_devices::tape::TapeError;

use super::drive::Drive;
use super::model::{Family, Model};

/// The reason why the control unit ended a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// The drive has no tape.
    NoTape,
    /// The drive ejected the tape, as the program asked.
    Unloaded,
    /// The drive does not have the command, or the data of the command are not correct.
    Command,
    /// The data on the tape have an error.
    Read,
    /// The drive could not write.
    Write,
    /// The program cannot write to this tape.
    Protected,
    /// The tape has no data after this position.
    Void,
    /// The tape ended in the middle of a block.
    Incomplete,
    /// The tape has no more space.
    Full,
    /// The tape cannot move back from its start.
    AtStart,
    /// The control unit does not permit more commands, because the position of the tape is not
    /// correct anymore.
    Fenced,
    /// The compression method is not known.
    Method,
    /// The tape does not have the block.
    NoBlock,
}

impl Fault {
    /// Makes the fault for an error of the tape.
    ///
    /// - `error`: the error.
    /// - `is_write`: the error occurred while the drive wrote.
    pub(super) fn of_tape(error: &TapeError, is_write: bool) -> Self {
        match error {
            TapeError::AtStart => Self::AtStart,
            TapeError::Empty => Self::Void,
            TapeError::Incomplete => Self::Incomplete,
            TapeError::UnknownMethod => Self::Method,
            TapeError::TooLong => Self::Command,
            TapeError::Full => Self::Full,
            TapeError::ReadOnly => Self::Protected,
            TapeError::Damaged | TapeError::Host(_) if is_write => Self::Write,
            TapeError::Damaged | TapeError::Host(_) => Self::Read,
        }
    }

    /// Returns the status for the channel.
    ///
    /// - `model`: the type of the drive.
    pub(super) fn status(self, model: &Model) -> UnitStatus {
        match self {
            // The drive did not start the command.
            Self::NoTape | Self::Command => UnitStatus::UNIT_CHECK,
            // The control unit can do commands for other drives during the unload operation.
            Self::Unloaded if !model.uses_cartridges() => {
                UnitStatus::FAILED | UnitStatus::CONTROL_UNIT_END
            }
            _ => UnitStatus::FAILED,
        }
    }

    /// Returns the first sense byte and the error recovery code of a cartridge drive.
    ///
    /// - `is_first_cartridge`: the drive is a 3480, which has no compression.
    fn cartridge(self, is_first_cartridge: bool) -> (u8, u8) {
        /// The error occurred in an operation that ended before this command.
        const DEFERRED: u8 = 0x02;
        match self {
            Self::NoTape => (Sense::INTERVENTION_REQUIRED, 0x43),
            Self::Unloaded => (Sense::INTERVENTION_REQUIRED, 0x2B),
            Self::Command => (Sense::COMMAND_REJECT, 0x27),
            Self::Read => (Sense::DATA_CHECK, 0x23),
            Self::Write => (Sense::DATA_CHECK, 0x25),
            Self::Protected => (Sense::COMMAND_REJECT, 0x30),
            Self::Void => (Sense::DATA_CHECK, 0x31),
            Self::Incomplete => (Sense::EQUIPMENT_CHECK, 0x36),
            Self::Full => (Sense::EQUIPMENT_CHECK, 0x38),
            Self::AtStart => (0, 0x39),
            Self::Fenced => (Sense::EQUIPMENT_CHECK | DEFERRED, 0x47),
            Self::Method if is_first_cartridge => (Sense::EQUIPMENT_CHECK, 0x47),
            Self::Method => (Sense::EQUIPMENT_CHECK, 0x5E),
            Self::NoBlock => (Sense::EQUIPMENT_CHECK, 0x44),
        }
    }

    /// Returns the first sense byte and the error recovery code of a streaming drive.
    fn streaming(self) -> (u8, u8) {
        match self {
            Self::NoTape | Self::Unloaded => (Sense::INTERVENTION_REQUIRED, 0x06),
            Self::Command => (Sense::COMMAND_REJECT, 0x0C),
            Self::Read | Self::Method => (Sense::DATA_CHECK, 0x09),
            Self::Write => (Sense::DATA_CHECK, 0x07),
            Self::Protected => (Sense::COMMAND_REJECT, 0x0B),
            Self::AtStart => (Sense::COMMAND_REJECT, 0x0D),
            Self::Void | Self::Incomplete | Self::Full | Self::Fenced | Self::NoBlock => {
                (Sense::EQUIPMENT_CHECK, 0x10)
            }
        }
    }

    /// Returns the sense bytes 0, 3, 4 and 7 of a drive that uses reels.
    fn reel(self) -> [u8; 4] {
        match self {
            Self::NoTape | Self::Unloaded => [Sense::INTERVENTION_REQUIRED, 0, 0, 0],
            Self::Command => [Sense::COMMAND_REJECT, 0, 0x01, 0],
            Self::Protected => [Sense::COMMAND_REJECT, 0, 0, 0],
            Self::Read | Self::Method => [Sense::DATA_CHECK, 0xC0, 0, 0],
            Self::Write => [Sense::DATA_CHECK, 0x60, 0, 0],
            Self::AtStart => [0; 4],
            Self::Void | Self::Incomplete | Self::Full | Self::Fenced | Self::NoBlock => {
                [Sense::EQUIPMENT_CHECK, 0, 0, 0x60]
            }
        }
    }
}

/// Makes the sense data.
///
/// - `fault`: the error. It is `None` if the program only asks for the state of the drive.
/// - `model`: the type of the drive.
/// - `drive`: the drive.
/// - `number`: the device number.
pub(super) fn sense(fault: Option<Fault>, model: &Model, drive: &Drive, number: u16) -> [u8; 32] {
    let mut bytes = [0; 32];
    match model.family {
        Family::Small | Family::Reel | Family::Dense => {
            let [first, third, fourth, seventh] = fault.map_or([0; 4], Fault::reel);
            (bytes[0], bytes[3], bytes[4], bytes[7]) = (first, third, fourth, seventh);
            add_reel_state(&mut bytes, drive);
            if model.family == Family::Small {
                // The drive has two densities.
                (bytes[5], bytes[6]) = (0x40, 0x22);
            } else {
                (bytes[5], bytes[6]) = (0xC0, 0x03);
                bytes[13..21].copy_from_slice(&[0x80, 0x01, 0, 0x01, 0, 0, 0xFF, 0xFF]);
            }
        }
        Family::Streaming => {
            (bytes[0], bytes[3]) = fault.map_or((0, 0), Fault::streaming);
            add_reel_state(&mut bytes, drive);
        }
        Family::Cartridge | Family::Enhanced | Family::Magstar => {
            let is_first = model.family == Family::Cartridge;
            (bytes[0], bytes[3]) = fault.map_or((0, 0), |fault| fault.cartridge(is_first));
            add_cartridge_state(&mut bytes, fault, drive, number);
            // The model of the drive is also in the serial number.
            bytes[27] = if is_first { 0xFC } else { 0xEC };
            if model.family == Family::Magstar {
                bytes[2] |= recovery(bytes[3]);
            }
        }
    }
    bytes
}

/// Adds the state of a drive that uses reels to its sense data.
///
/// - `bytes`: the sense data.
/// - `drive`: the drive.
fn add_reel_state(bytes: &mut [u8; 32], drive: &Drive) {
    /// The second byte: the drive is ready.
    const READY: u8 = 0x40;
    /// The second byte: the drive is not ready.
    const NOT_READY: u8 = 0x20;
    const AT_START: u8 = 0x08;
    const PROTECTED: u8 = 0x02;
    /// The fifth byte: the tape is near its end.
    const NEAR_END: u8 = 0x40;
    match drive.tape() {
        None => {
            bytes[0] |= Sense::INTERVENTION_REQUIRED;
            bytes[1] = NOT_READY | PROTECTED;
        }
        Some(tape) => {
            bytes[1] = READY;
            if tape.is_at_start() {
                bytes[1] |= AT_START;
            }
            if drive.is_protected() {
                bytes[1] |= PROTECTED;
            }
            if tape.is_near_end() {
                bytes[4] |= NEAR_END;
            }
        }
    }
}

/// Adds the state of a cartridge drive to its sense data.
///
/// - `bytes`: the sense data.
/// - `fault`: the error.
/// - `drive`: the drive.
/// - `number`: the device number. The serial number contains it.
fn add_cartridge_state(bytes: &mut [u8; 32], fault: Option<Fault>, drive: &Drive, number: u16) {
    const ONLINE: u8 = 0x40;
    const AT_START: u8 = 0x08;
    const PROTECTED: u8 = 0x02;
    /// The third byte: the data come from the first channel adapter.
    const FIRST_ADAPTER: u8 = 0x20;
    /// Byte 7: the format of the data for an error, and after the drive ejected the tape.
    const FORMATS: [u8; 2] = [0x20, 0x22];
    bytes[1] = ONLINE;
    match drive.tape() {
        None => {
            bytes[0] |= Sense::INTERVENTION_REQUIRED;
            bytes[1] |= PROTECTED;
        }
        Some(tape) => {
            if tape.is_at_start() {
                bytes[1] |= AT_START;
            }
            if drive.is_protected() {
                bytes[1] |= PROTECTED;
            }
        }
    }
    bytes[2] = FIRST_ADAPTER;
    let is_unloaded = fault == Some(Fault::Unloaded);
    bytes[7] = FORMATS[usize::from(is_unloaded)];
    if !is_unloaded {
        // The drive has compression and an improved buffer.
        bytes[25] = 0x06 | u8::from(drive.has_loader());
    }
    let [high, low] = number.to_be_bytes();
    let last = low & 0x0F;
    bytes[28..31].copy_from_slice(&[high >> 4, (high << 4) | (low >> 4), (last << 4) | last]);
}

/// Returns the bits in the third sense byte of a 3590 that tell the program how to continue after
/// an error, and if the error must go to the log.
///
/// - `code`: the error recovery code.
fn recovery(code: u8) -> u8 {
    const CONTINUE: u8 = 0x40;
    const TRY_LATER: u8 = 0xC0;
    const TEMPORARY_LOG: u8 = 0x08;
    const PERMANENT_LOG: u8 = 0x10;
    let action = match code {
        0x2B => CONTINUE,
        0x33 | 0x43 => TRY_LATER,
        _ => 0,
    };
    let log = match code {
        0x00 | 0x27 | 0x2B | 0x30 | 0x38 | 0x39 | 0x43 | 0x44 => 0,
        0x33 => TEMPORARY_LOG,
        _ => PERMANENT_LOG,
    };
    action | log
}
