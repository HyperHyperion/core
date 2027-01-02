// SPDX-License-Identifier: QPL-1.0
// TAPEDEV.C    (C) Copyright Roger Bowler, 1999-2012
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapedev.c and tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control units of the tape drives.
//!
//! The module `model` has the differences between the drives, and `drive` has the tape, the
//! display and the automatic loader. The modules `operation` and `subsystem` each add one group
//! of commands to [`TapeUnit`]. The module `sense` makes the sense data.

mod command;
mod display;
mod drive;
mod model;
mod operation;
mod sense;
mod subsystem;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Outcome, Sense, Transfer, UnitStatus};
use hh_text::CodePage;

use crate::device::{Notice, device_number, identifier, lock};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel};
use command as code;
use drive::Drive;
use model::{Family, Model, Need};
use sense::Fault;
use subsystem::{Ownership, SubsystemData};

/// The types of tape drives.
pub(crate) struct TapeType;

impl DeviceType for TapeType {
    fn names(&self) -> &'static [&'static str] {
        &model::NAMES
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let model = Model::named(name).expect("each name has a model");
        let drive = Arc::new(Mutex::new(Drive::new(model, arguments, environment.page)?));
        let unit = TapeUnit {
            drive: Arc::clone(&drive),
            model,
            identifier: identifier(model.control_unit, model.device),
            is_identified: !model.is_old || environment.identifies_old_devices,
            sense: Sense::new(model.sense_length),
            has_sense: false,
            chain: Chain::default(),
            ownership: Ownership::default(),
            subsystem_data: None,
            is_intercepted: false,
            is_fenced: false,
            buffer: Vec::new(),
            page: environment.page,
            line: line.clone(),
            tell: environment.tell.clone(),
        };
        Ok(Device { unit: Box::new(unit), panel: Box::new(TapePanel(drive)) })
    }
}

/// The side for the operator.
struct TapePanel(Arc<Mutex<Drive>>);

impl Panel for TapePanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::Tape
    }

    fn describe(&self) -> String {
        lock(&self.0).describe()
    }
}

/// The result of a command.
type Done = Result<UnitStatus, Fault>;

/// Reads the parameters of a command. If the program does not supply all of them, the result is
/// an error.
///
/// - `data`: the data of the command.
fn parameters<const N: usize>(data: &mut Transfer<'_>) -> Result<[u8; N], Fault> {
    let mut bytes = [0; N];
    if data.take(&mut bytes) == N { Ok(bytes) } else { Err(Fault::Command) }
}

/// The options that a channel program sets for itself.
#[derive(Clone, Copy, Debug, Default)]
struct Chain {
    /// The control unit rejects the commands that only the operating system uses.
    inhibits_supervisor: bool,
    /// Each block goes to the disk of the host before the command ends.
    writes_immediately: bool,
}

/// The control unit of a tape drive.
struct TapeUnit {
    drive: Arc<Mutex<Drive>>,
    model: &'static Model,
    identifier: [u8; 7],
    /// The command `SENSE ID` is available.
    is_identified: bool,
    sense: Sense,
    /// The sense data are for an error that the program did not read yet.
    has_sense: bool,
    chain: Chain,
    ownership: Ownership,
    subsystem_data: SubsystemData,
    /// The control unit must reject the next function for the subsystem.
    is_intercepted: bool,
    /// The position of the tape is not correct. The program must rewind the tape.
    is_fenced: bool,
    /// The data of one block.
    buffer: Vec<u8>,
    page: &'static CodePage,
    line: DeviceLine,
    tell: Notice,
}

impl TapeUnit {
    /// The bits of a block number on the drives that have short numbers.
    const SHORT_NUMBER: u32 = 0x003F_FFFF;

    /// Returns true if a block number has 32 bits.
    fn has_long_numbers(&self) -> bool {
        self.model.family == Family::Magstar
    }

    /// Executes a command, and returns the status or the error.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn run(&mut self, command: &Command, data: &mut Transfer<'_>) -> Done {
        let Command { code, count, previous, .. } = *command;
        if previous.is_none() {
            self.chain = Chain::default();
            self.subsystem_data = None;
        }
        // The data of the subsystem are only for the next command.
        if self.subsystem_data.is_some() && code != code::READ_SUBSYSTEM_DATA {
            return Err(Fault::Command);
        }
        let need = self.model.need(code).ok_or(Fault::Command)?;
        if need == Need::Tape && lock(&self.drive).tape().is_none() {
            return Err(Fault::NoTape);
        }
        let can_ignore_fence = need == Need::Nothing && code != code::WRITE_IMMEDIATELY;
        if self.is_fenced
            && !can_ignore_fence
            && !matches!(code, code::REWIND | code::REWIND_UNLOAD)
        {
            return Err(Fault::Fenced);
        }
        if need == Need::Ignored {
            if !self.is_immediate(code) {
                data.ignore_rest();
            }
            return Ok(UnitStatus::COMPLETE);
        }
        match code {
            code::WRITE => self.write_block(count, data),
            code::WRITE_MARK => self.write_mark(),
            code::ERASE_GAP => self.erase_gap(),
            code::ERASE_ALL => self.erase_all(previous),
            code::READ
            | code::READ_FORWARD
            | code::READ_BACKWARD
            | code::READ_PREVIOUS
            | code::FORWARD_BLOCK
            | code::BACKWARD_BLOCK
            | code::FORWARD_FILE
            | code::BACKWARD_FILE => self.move_tape(code, data),
            code::REWIND => self.rewind(),
            code::REWIND_UNLOAD => self.unload(),
            code::LOCATE => self.locate(data),
            // The buffer of the drive is always empty after this command.
            code::SYNCHRONIZE | code::READ_BUFFER => self.synchronize(),
            code::WRITE_IMMEDIATELY => {
                self.chain.writes_immediately = true;
                self.synchronize()
            }
            code::SENSE_PATH_GROUP => self.sense_path_group(previous.is_none(), data),
            code::SET_PATH_GROUP => self.set_path_group(previous.is_none(), data),
            code::ASSIGN => self.assign(data),
            code::UNASSIGN => self.unassign(data),
            code::CONTROL_ACCESS => self.control_access(data),
            code::SET_MODE => self.set_mode(data),
            code::SUBSYSTEM_FUNCTION => self.subsystem_function(data),
            code::READ_SUBSYSTEM_DATA => self.read_subsystem_data(data),
            code::LOAD_DISPLAY => self.load_display(data),
            code::SUSPEND_RECONNECTION => {
                self.must_permit_supervisor().map(|()| UnitStatus::COMPLETE)
            }
            code::SENSE => self.sense_state(data),
            _ => self.identify(code, previous, data),
        }
    }

    /// Does a command that only reads information about the drive.
    ///
    /// - `code`: the command code.
    /// - `previous`: the command before this one.
    /// - `data`: the data of the command.
    fn identify(&mut self, code: u8, previous: Option<u8>, data: &mut Transfer<'_>) -> Done {
        /// The number of bytes in the log of a cartridge drive.
        const LOG: usize = 32;
        /// The answer to the command that reads the identification of the last operation. All
        /// operations are complete when their command ends.
        const MESSAGE: [u8; 10] = [0, 10, 2, 1, 0, 0, 0, 0, 0, 0];
        match code {
            code::SENSE_IDENTIFIER if self.is_identified => _ = data.put(&self.identifier),
            code::READ_BLOCK_NUMBER => {
                // The buffer of the drive is empty. Thus the two positions are the same.
                let number = self.block_number();
                data.put(&number);
                data.put(&number);
            }
            code::READ_LOG => _ = data.put(&[0; LOG]),
            code::READ_AND_RESET_LOG => {
                self.forget_sense();
                data.put(self.sense.bytes());
            }
            code::READ_MESSAGE if previous.is_some_and(|code| code & 0x03 == 0x01) => {
                data.put(&MESSAGE);
            }
            code::READ_CHARACTERISTICS => _ = data.put(&self.model.characteristics()),
            code::READ_CONFIGURATION => {
                _ = data.put(&self.model.configuration(device_number(&self.line)))
            }
            code::MEDIUM_SENSE => {
                let mut bytes = [0; 128];
                // The low bits of the first byte tell if the drive has a tape.
                bytes[0] = lock(&self.drive).tape().is_some().into();
                data.put(&bytes);
            }
            code::NO_OPERATION => {}
            _ => return Err(Fault::Command),
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the sense data.
    ///
    /// - `data`: the data of the command.
    fn sense_state(&mut self, data: &mut Transfer<'_>) -> Done {
        if !self.has_sense {
            self.set_sense(None);
        }
        data.put(self.sense.bytes());
        self.forget_sense();
        Ok(UnitStatus::COMPLETE)
    }

    /// Makes the sense data.
    ///
    /// - `fault`: the error, or `None` for the state of the drive.
    fn set_sense(&mut self, fault: Option<Fault>) {
        let bytes = sense::sense(fault, self.model, &lock(&self.drive), device_number(&self.line));
        let sense = self.sense.bytes_mut();
        let length = sense.len();
        sense.copy_from_slice(&bytes[..length]);
        self.has_sense = fault.is_some();
    }

    /// Removes the sense data.
    fn forget_sense(&mut self) {
        self.sense.clear();
        self.has_sense = false;
    }

    /// Ejects the tape. The automatic loader then puts the next tape into the drive.
    fn unload(&mut self) -> Done {
        /// The time between two attempts to tell the program about the next tape.
        const INTERVAL: Duration = Duration::from_millis(10);
        let mut drive = lock(&self.drive);
        drive.unload();
        self.is_fenced = false;
        if drive.has_loader() {
            let (drive, line) = (Arc::clone(&self.drive), self.line.clone());
            // The program sees an empty drive first. Then the drive becomes ready.
            thread::spawn(move || {
                thread::sleep(INTERVAL);
                if let Ok(true) = lock(&drive).load_next() {
                    while line.present(UnitStatus::DEVICE_END) == Outcome::Busy {
                        thread::sleep(INTERVAL);
                    }
                }
            });
        }
        Err(Fault::Unloaded)
    }
}

impl ControlUnit for TapeUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        if self.is_identified { &self.identifier } else { &[] }
    }

    fn is_immediate(&self, code: u8) -> bool {
        self.model.is_immediate(code)
    }

    fn reset(&mut self) {
        self.forget_sense();
        self.ownership = Ownership::default();
        self.subsystem_data = None;
        self.is_intercepted = false;
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.run(command, data).unwrap_or_else(|fault| {
            self.set_sense(Some(fault));
            fault.status(self.model)
        })
    }

    /// Executes a command. The type of the drive tells which commands it has. Thus this control
    /// unit does not have a different function for the usual commands.
    fn perform(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.execute(command, data)
    }
}
