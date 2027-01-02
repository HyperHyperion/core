// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control units of the disks that have tracks with records.
//!
//! A command has the type [`Operation`](operation::Operation). The modules `read`, `search`,
//! `write`, `extended` and `subsystem` each add one group of commands to this type. The module
//! `chain` has the information that stays from one command to the next one, and the module
//! `properties` has the differences between the control units.

mod chain;
mod command;
mod extended;
mod operation;
mod parameters;
mod position;
mod properties;
mod read;
mod search;
mod sense;
mod subsystem;
mod write;

use std::path::Path;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::disk::model::DiskType;
use hh_devices::disk::shared::{DiskDescription, RemoteDisk};
use hh_devices::disk::{Access, Disk, DiskError, SERIAL_LENGTH, SerialNumber, open};

use crate::arguments::{Argument, host_error};
use crate::device::{description, type_number};
use crate::disk_image::{DiskPanel, HostError, ImageOptions};
use crate::{ConfigurationError, Device, DeviceType, Environment, Location};
use chain::Chain;
use operation::Operation;
use position::Position;
use properties::{ControlUnitModel, Properties};
use sense::Fault;
use subsystem::PathGroup;

/// The types of disks.
pub(crate) struct TrackDiskType;

impl DeviceType for TrackDiskType {
    fn names(&self) -> &'static [&'static str] {
        &["2305", "2311", "2314", "3330", "3340", "3350", "3375", "3380", "3390", "9345"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let file = arguments.first().ok_or(ConfigurationError::Missing("the disk image"))?;
        let options = Options::read(arguments, ImageOptions::new(file, environment))?;
        let (shadows, access) = (options.image.shadows.as_deref(), options.image.access);
        let wrong_image = |reason: &str| ConfigurationError::Argument {
            position: 1,
            text: file.clone(),
            reason: reason.to_owned(),
        };
        let mut control_unit = options.control_unit;
        let store = match &options.image.remote {
            None => open(Path::new(file), shadows, access).map_err(host_error(file))?,
            Some(address) => {
                let store = options.image.connect(address, false)?;
                let unit = remote_control_unit(type_number(name), control_unit, store.properties());
                control_unit = unit.map_err(wrong_image)?;
                Box::new(store)
            }
        };
        let access = access.with_shadows(shadows.is_some());
        let (geometry, file_count) = (store.geometry(), store.file_count());
        let serial = options.serial.unwrap_or_else(|| store.serial());
        let disk_type = DiskType::with_cylinders(type_number(name), geometry.cylinders)
            .ok_or_else(|| wrong_image("this disk type does not have so many cylinders"))?;
        if u32::from(disk_type.family.heads) != geometry.heads {
            return Err(wrong_image("the disk image is for a different disk type"));
        }
        let control_unit = control_unit.unwrap_or_else(|| {
            ControlUnitModel::named(disk_type.family.control_unit)
                .expect("the control unit of each disk type exists")
        });
        let mut properties = Properties {
            disk_type,
            control_unit,
            cylinders: geometry.cylinders,
            serial,
            identifier: Vec::new(),
            page: environment.page,
            line: line.clone(),
        };
        properties.set_identifier(environment.identifies_old_devices);
        let text = description(
            file,
            &[
                ("ro", access != Access::ReadWrite),
                ("fw", access == Access::PretendsToWrite),
                (&format!("[cu {}]", control_unit.name), true),
                (&format!("[{} cyls]", geometry.cylinders), true),
                (&format!("[{file_count} files]"), file_count > 1),
            ],
        );
        let description = DiskDescription {
            identifier: properties.identifier.clone(),
            characteristics: properties.characteristics().to_vec(),
            serial,
            control_unit: (control_unit.unit_type, control_unit.model),
            access,
            blocks: None,
        };
        let Location { set, number, .. } = environment.location;
        let store = environment.disks.share(set, number, store, description);
        let error = HostError::default();
        let unit = DiskUnit {
            disk: Disk::new(store, access),
            sense: Sense::new(control_unit.sense_length),
            properties,
            state: DiskState {
                chain: Chain::new(geometry),
                position: Position::default(),
                path_group: PathGroup::default(),
                is_reserved: false,
                is_intercepted: false,
                error: error.clone(),
            },
            has_lost_data: false,
        };
        Ok(Device { unit: Box::new(unit), panel: Box::new(DiskPanel::new(text, error)) })
    }
}

/// The options of a disk in the configuration.
#[derive(Default)]
struct Options {
    image: ImageOptions,
    control_unit: Option<&'static ControlUnitModel>,
    serial: Option<SerialNumber>,
}

impl Options {
    /// Reads the options.
    ///
    /// - `arguments`: the arguments. The first one is not an option.
    /// - `image`: the usual options of the disk image.
    fn read(arguments: &[String], image: ImageOptions) -> Result<Self, ConfigurationError> {
        let mut options = Self { image, ..Self::default() };
        for argument in Argument::all(arguments, 1) {
            if let Some(name) = argument.value("cu") {
                let unit = ControlUnitModel::named(name);
                let unit = unit.ok_or_else(|| argument.error("the control unit does not exist"))?;
                options.control_unit = Some(unit);
                continue;
            }
            if let Some(digits) = argument.value("ser") {
                let serial = digits.as_bytes().try_into().ok();
                let serial = serial
                    .filter(|serial: &SerialNumber| serial.iter().all(u8::is_ascii_digit))
                    .ok_or_else(|| {
                        argument.error(format!("a serial number has {SERIAL_LENGTH} digits"))
                    })?;
                options.serial = Some(serial);
                continue;
            }
            if !options.image.accept(argument)? {
                return Err(argument.unknown());
            }
        }
        Ok(options)
    }
}

/// Returns the control unit of a disk that a different emulator has. Both emulators must have
/// the same one, because the program reads its type from the disk. Without one, the disk type
/// selects it.
///
/// - `expected`: the disk type in the configuration.
/// - `selected`: the control unit in the configuration.
/// - `disk`: the properties of the disk.
fn remote_control_unit(
    expected: u16,
    selected: Option<&'static ControlUnitModel>,
    disk: RemoteDisk,
) -> Result<Option<&'static ControlUnitModel>, &'static str> {
    let (device_type, control_unit) = match disk {
        RemoteDisk::Tracks { device_type, control_unit, .. } => (device_type, control_unit),
        RemoteDisk::Blocks(_) => return Err("the disk of the server has blocks"),
    };
    if device_type != expected {
        return Err("the disk of the server has a different disk type");
    }
    // An old server does not tell its control unit.
    let Some(numbers) = control_unit else { return Ok(selected) };
    let is_same = |unit: &&ControlUnitModel| (unit.unit_type, unit.model) == numbers;
    match selected {
        Some(unit) if is_same(&unit) => Ok(selected),
        Some(_) => Err("the disk of the server has a different control unit"),
        None => match ControlUnitModel::all().find(is_same) {
            None => Err("the control unit of the server does not exist"),
            unit => Ok(unit),
        },
    }
}

/// The state of a disk.
struct DiskState {
    /// The information about the current channel program.
    chain: Chain,
    position: Position,
    /// The identification of the path group. It is zero if there is no group.
    path_group: PathGroup,
    /// A system reserved the disk.
    is_reserved: bool,
    /// The control unit must reject the next diagnostic command.
    is_intercepted: bool,
    error: HostError,
}

impl DiskState {
    /// Keeps the text of a host error for the operator, and returns the error for the program.
    ///
    /// - `error`: the error.
    fn report(&self, error: DiskError) -> Fault {
        if let DiskError::Host(error) = &error {
            self.error.keep(error);
        }
        error.into()
    }
}

/// The control unit of a disk.
struct DiskUnit {
    disk: Disk,
    properties: Properties,
    sense: Sense,
    state: DiskState,
    /// The host could not write the last changes of a channel program, or could not get the disk from
    /// a different emulator. The program gets this error with its next command.
    has_lost_data: bool,
}

impl DiskUnit {
    /// Executes a command, and returns the status or the error.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn run(&mut self, command: &Command, data: &mut Transfer<'_>) -> Result<UnitStatus, Fault> {
        if command.previous.is_none() {
            self.state.chain = Chain::new(self.disk.geometry());
        }
        if command.code != code::SENSE && std::mem::take(&mut self.has_lost_data) {
            return Err(Fault::EQUIPMENT);
        }
        let (disk, properties, state) = (&mut self.disk, &self.properties, &mut self.state);
        let status = Operation { disk, properties, state, command }.run(data)?;
        self.state.chain.commands += 1;
        // The commands that reserve and release the disk also read the sense data.
        if matches!(
            command.code,
            code::SENSE | command::RESERVE | command::UNCONDITIONAL_RESERVE | command::RELEASE
        ) {
            return Ok(self.read_sense(data));
        }
        Ok(status)
    }

    /// Keeps an error that did not occur during a command. The next command reports it.
    ///
    /// - `result`: the result of the function.
    fn keep(&mut self, result: Result<(), DiskError>) {
        if let Err(error) = result {
            self.state.report(error);
            self.has_lost_data = true;
        }
    }

    /// Writes the sense data for an error.
    ///
    /// - `fault`: the error.
    /// - `code`: the code of the command.
    fn set_sense(&mut self, fault: Fault, code: u8) {
        let operation = command::overflow_operation(code);
        fault.write(&mut self.sense, &self.properties, &self.state.position, operation);
    }
}

impl ControlUnit for DiskUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        &self.properties.identifier
    }

    fn begin(&mut self) {
        self.state.position.forget();
        let result = self.disk.begin().map(drop);
        self.keep(result);
    }

    fn end(&mut self) {
        let result = self.disk.end();
        self.keep(result);
    }

    fn reset(&mut self) {
        self.sense.clear();
        if std::mem::take(&mut self.state.is_reserved) {
            let result = self.disk.release();
            self.keep(result);
        }
        self.state.path_group = PathGroup::default();
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.run(command, data).unwrap_or_else(|fault| {
            self.set_sense(fault, command.code);
            UnitStatus::FAILED
        })
    }

    fn read_sense(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        if self.sense.bytes()[..2] == [0; 2] {
            self.set_sense(Fault::NONE, code::SENSE);
        }
        data.put(self.sense.bytes());
        self.sense.clear();
        UnitStatus::COMPLETE
    }

    /// Executes a command. All commands must follow the rules for the sequence of commands. Thus
    /// this control unit does not have a different function for the usual commands.
    fn perform(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.execute(command, data)
    }
}
