// SPDX-License-Identifier: QPL-1.0
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands for the control unit of the cartridge drives: path groups, the assignment of a
//! drive, messages, and the options of a channel program.

use hh_channel::{Transfer, UnitStatus};

use super::model::feature;
use super::sense::Fault;
use super::{Done, TapeUnit, parameters};
use crate::device::lock;

/// The identification of a path group, or the password of a drive.
type Key = [u8; 11];

/// The value of a key that the program did not set.
const NO_KEY: Key = [0; 11];

/// The state of the path group.
mod group {
    /// The path is part of a group.
    pub(super) const GROUPED: u8 = 0xC0;
    /// The program assigned the drive to the path group.
    pub(super) const ASSIGNED: u8 = 0x30;
}

/// The relation between the drive and the systems that use it.
#[derive(Clone, Debug, Default)]
pub(super) struct Ownership {
    state: u8,
    path_group: Key,
    password: Key,
}

/// The data that the command `READ SUBSYSTEM DATA` gives to the program.
pub(super) type SubsystemData = Option<Vec<u8>>;

impl TapeUnit {
    /// Reads the state and the identification of the path group.
    ///
    /// - `is_first`: the command is the first one of the channel program.
    /// - `data`: the data of the command.
    pub(super) fn sense_path_group(&mut self, is_first: bool, data: &mut Transfer<'_>) -> Done {
        self.must_be_alone(is_first)?;
        data.put(&[self.ownership.state]);
        data.put(&self.ownership.path_group);
        Ok(UnitStatus::COMPLETE)
    }

    /// Changes the path group.
    ///
    /// - `is_first`: the command is the first one of the channel program.
    /// - `data`: the data of the command.
    pub(super) fn set_path_group(&mut self, is_first: bool, data: &mut Transfer<'_>) -> Done {
        const FUNCTION: u8 = 0x60;
        const ESTABLISH: u8 = 0x00;
        const DISBAND: u8 = 0x20;
        self.must_be_alone(is_first)?;
        let [function, key @ ..]: [u8; 12] = parameters(data)?;
        match function & FUNCTION {
            ESTABLISH => {
                let current = self.ownership.path_group;
                if current != NO_KEY && current != key {
                    return Err(Fault::Command);
                }
                (self.ownership.path_group, self.ownership.state) = (key, group::GROUPED);
            }
            DISBAND => self.ownership.state = 0,
            _ => (self.ownership.path_group, self.ownership.state) = (NO_KEY, 0),
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Assigns the drive to the path group of the program.
    ///
    /// - `data`: the data of the command.
    pub(super) fn assign(&mut self, data: &mut Transfer<'_>) -> Done {
        self.must_permit_supervisor()?;
        let key: Key = parameters(data)?;
        if key != NO_KEY && key != self.ownership.path_group {
            return Err(Fault::Command);
        }
        self.ownership.state |= group::ASSIGNED;
        Ok(UnitStatus::COMPLETE)
    }

    /// Releases the drive.
    ///
    /// - `data`: the data of the command.
    pub(super) fn unassign(&mut self, data: &mut Transfer<'_>) -> Done {
        self.must_permit_supervisor()?;
        let _: Key = parameters(data)?;
        self.ownership = Ownership::default();
        Ok(UnitStatus::COMPLETE)
    }

    /// Sets or examines the password of the drive.
    ///
    /// - `data`: the data of the command.
    pub(super) fn control_access(&mut self, data: &mut Transfer<'_>) -> Done {
        const SET_PASSWORD: u8 = 0x00;
        const ENABLE: u8 = 0x80;
        const DISABLE: u8 = 0x40;
        self.must_permit_supervisor()?;
        let [function, key @ ..]: [u8; 12] = parameters(data)?;
        let password = &mut self.ownership.password;
        let is_free = *password == NO_KEY;
        let is_correct = match function {
            SET_PASSWORD => {
                let is_assigned = self.ownership.state & group::ASSIGNED != 0;
                let is_correct = key != NO_KEY && is_assigned && (is_free || *password == key);
                if is_correct {
                    *password = key;
                }
                is_correct
            }
            ENABLE => !is_free && *password == key,
            DISABLE => is_free || *password == key,
            _ => false,
        };
        if is_correct { Ok(UnitStatus::COMPLETE) } else { Err(Fault::Command) }
    }

    /// Changes the options of the channel program.
    ///
    /// - `data`: the data of the command.
    pub(super) fn set_mode(&mut self, data: &mut Transfer<'_>) -> Done {
        const WRITE_IMMEDIATELY: u8 = 0x20;
        const INHIBIT_SUPERVISOR: u8 = 0x10;
        self.must_permit_supervisor()?;
        let [mode]: [u8; 1] = parameters(data)?;
        // The bit for the compression has no effect, because the operator selects it.
        self.chain.inhibits_supervisor |= mode & INHIBIT_SUPERVISOR != 0;
        self.chain.writes_immediately |= mode & WRITE_IMMEDIATELY != 0;
        Ok(UnitStatus::COMPLETE)
    }

    /// Does a function of the control unit.
    ///
    /// - `data`: the data of the command.
    pub(super) fn subsystem_function(&mut self, data: &mut Transfer<'_>) -> Done {
        /// Prepares the data for the command `READ SUBSYSTEM DATA`.
        const PREPARE_DATA: u8 = 0x18;
        const SET_INTERCEPT: u8 = 0x1B;
        const MESSAGE_NOT_SUPPORTED: u8 = 0x1C;
        const START_LOGGING: u8 = 0x80;
        const STOP_LOGGING: u8 = 0x81;
        const START_ACCESS_CONTROL: u8 = 0x82;
        const STOP_ACCESS_CONTROL: u8 = 0x83;
        const REMOVE_FENCE: u8 = 0x90;
        const PIN: u8 = 0xA1;
        const UNPIN: u8 = 0xA2;
        /// The bits of the access control: the protection, the compression and the recovery.
        const ACCESS: u8 = 0xB8;
        const PROTECTION: u8 = 0x80;
        self.must_permit_supervisor()?;
        let mut bytes = [0; 20];
        let length = data.take(&mut bytes);
        let parameter = bytes[2];
        let (needed, is_correct) = match bytes[0] {
            PREPARE_DATA => {
                let is_message = bytes[6] == 0x03 && bytes[2..6] == [0; 4] && bytes[7] == 0;
                (12, is_message)
            }
            SET_INTERCEPT => (2, self.model.has_feature(feature::INTERCEPT)),
            MESSAGE_NOT_SUPPORTED => (8, matches!(parameter, 1 | 2) && bytes[6..8] == [0; 2]),
            START_LOGGING | STOP_LOGGING => (3, matches!(parameter, 1 | 2)),
            START_ACCESS_CONTROL | STOP_ACCESS_CONTROL => {
                (4, parameter != 0 && parameter & !ACCESS == 0)
            }
            REMOVE_FENCE | UNPIN => (2, true),
            PIN => (3, matches!(parameter, 0 | 1)),
            _ => (0, false),
        };
        if bytes[1] != 0 || length < needed || !is_correct {
            return Err(Fault::Command);
        }
        match bytes[0] {
            PREPARE_DATA | SET_INTERCEPT if std::mem::take(&mut self.is_intercepted) => {
                return Err(Fault::Command);
            }
            SET_INTERCEPT => self.is_intercepted = true,
            PREPARE_DATA => self.subsystem_data = Some(message(&bytes[8..12])),
            START_ACCESS_CONTROL | STOP_ACCESS_CONTROL if parameter & PROTECTION != 0 => {
                lock(&self.drive).protect(bytes[0] == START_ACCESS_CONTROL);
            }
            REMOVE_FENCE => self.is_fenced = false,
            // The other functions have no effect on an emulated drive.
            _ => {}
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the data that the command before this one prepared.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_subsystem_data(&mut self, data: &mut Transfer<'_>) -> Done {
        data.put(&self.subsystem_data.take().ok_or(Fault::Command)?);
        Ok(UnitStatus::COMPLETE)
    }

    /// Shows a message of the program on the display.
    ///
    /// - `data`: the data of the command.
    pub(super) fn load_display(&mut self, data: &mut Transfer<'_>) -> Done {
        self.must_permit_supervisor()?;
        let mut bytes = [0; 17];
        let length = data.take(&mut bytes);
        let message = {
            let mut drive = lock(&self.drive);
            let is_loaded = drive.tape().is_some();
            drive.display_mut().and_then(|display| {
                let old = display.message();
                display.load(&bytes[..length], is_loaded, self.page);
                display.message().filter(|new| old.as_ref() != Some(new))
            })
        };
        if let Some(message) = message {
            (self.tell)(format!("the display shows {message}"));
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the command is not the only one of the channel program, or if the
    /// channel program does not permit it.
    ///
    /// - `is_first`: the command is the first one of the channel program.
    fn must_be_alone(&self, is_first: bool) -> Result<(), Fault> {
        self.must_permit_supervisor()?;
        if is_first { Ok(()) } else { Err(Fault::Command) }
    }

    /// Returns an error if the channel program does not permit the commands that only the
    /// operating system uses.
    pub(super) fn must_permit_supervisor(&self) -> Result<(), Fault> {
        if self.chain.inhibits_supervisor { Err(Fault::Command) } else { Ok(()) }
    }
}

/// Makes the message of the control unit about an operation. All operations are complete when
/// their command ends. Thus there is never a true message.
///
/// - `operation`: the identification of the operation. If it is zero, the program asks for a
///   message about any operation.
fn message(operation: &[u8]) -> Vec<u8> {
    let (start, end): (&[u8], &[u8]) = match operation {
        [0, 0, 0, 0] => (&[0, 9, 0x00, 0x00], &[0]),
        _ => (&[0, 10, 0x02, 0x01], &[0, 0]),
    };
    [start, operation, end].concat()
}
