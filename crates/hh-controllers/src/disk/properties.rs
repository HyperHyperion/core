// SPDX-License-Identifier: QPL-1.0
// DASDTAB.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from dasdtab.c and ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The properties of a disk and of its control unit, and the data that describe them to the
//! program.

use hh_channel::DeviceLine;
use hh_devices::disk::SerialNumber;
use hh_devices::disk::model::{Capacity, DiskType};
use hh_text::CodePage;

use crate::device::{device_number, identifier};

/// The number of bytes in the device characteristics.
pub(super) const CHARACTERISTICS_LENGTH: usize = 64;
/// The number of bytes in the configuration data.
pub(super) const CONFIGURATION_LENGTH: usize = 256;
/// The number of devices in a subsystem.
const DEVICES_IN_SUBSYSTEM: u16 = 32;
/// The device class of disks that have tracks with records.
const DISK_CLASS: u8 = 0x20;

/// A type of control unit.
#[derive(Debug)]
pub(super) struct ControlUnitModel {
    pub(super) name: &'static str,
    /// The number of the type, such as hexadecimal 3990.
    pub(super) unit_type: u16,
    /// The number of the model. Some bits show the available functions.
    pub(super) model: u8,
    /// The code of the type in the device characteristics.
    pub(super) code: u8,
    /// The functions of the device and of the control unit.
    functions: u8,
    /// The functions of the storage director and of the subsystem.
    features: u32,
    /// The codes of the commands that the answer to `SENSE ID` contains.
    commands: &'static [u32],
    /// The number of sense bytes.
    pub(super) sense_length: usize,
}

/// Makes the list of control units: the name, the type, the model, the code, the functions, the
/// features, the commands and the number of sense bytes.
macro_rules! control_units {
    ($($name:literal $unit_type:literal $model:literal $code:literal $functions:literal
       $features:literal [$($command:literal)*] $sense_length:literal,)+) => {
        &[$(ControlUnitModel {
            name: $name,
            unit_type: $unit_type,
            model: $model,
            code: $code,
            functions: $functions,
            features: $features,
            commands: &[$($command),*],
            sense_length: $sense_length,
        },)+]
    };
}

/// All types of control units. The subsystems with a cache report data striping, because the
/// operating system needs it for some data sets. The host can supply this function.
const CONTROL_UNITS: &[ControlUnitModel] = control_units![
    "2105" 0x2105 0xE8 0x1B 0x48 0x528070B7 [0x40FA0100 0x41270004 0x423E01A0 0x433E0008] 32,
    "2107" 0x2107 0xE8 0x1F 0x48 0x528010B7 [0x40FA0100 0x41270004 0x423E01A0 0x433E0008] 32,
    "2314" 0x2314 0x00 0x00 0x00 0x00000000 [] 6,
    "2835" 0x2835 0x00 0x00 0x00 0x00000000 [] 24,
    "2841" 0x2841 0x00 0x00 0x00 0x00000000 [] 6,
    "3830" 0x3830 0x02 0x00 0x00 0x00000000 [] 24,
    "3880" 0x3880 0x05 0x09 0x00 0x80000000 [] 24,
    "3880-1" 0x3880 0x01 0x0D 0x00 0x80000000 [] 24,
    "3880-3" 0x3880 0xC3 0x09 0x00 0x80000000 [] 24,
    "3990" 0x3990 0xC2 0x10 0x00 0xD2000000 [0x40FA0100] 32,
    "3990-2" 0x3990 0xC2 0x05 0x00 0xD0000000 [0x40FA0100] 32,
    "3990-3" 0x3990 0xEC 0x06 0x00 0xD0801094 [0x40FA0100 0x41270004 0x423E0040] 32,
    "3990-6" 0x3990 0xE9 0x15 0x40 0x50001096 [0x40FA0100 0x41270004 0x423E0060] 32,
    "9343" 0x9343 0xE0 0x11 0x00 0x52801003 [0x40FA0100 0x41270004 0x423E0040] 32,
    "9343-0" 0x9343 0xE0 0x11 0x00 0x80000000 [] 32,
];

impl ControlUnitModel {
    /// Finds a type.
    ///
    /// - `name`: the name, such as `3990-6`.
    pub(super) fn named(name: &str) -> Option<&'static Self> {
        CONTROL_UNITS.iter().find(|unit| unit.name == name)
    }

    /// Returns all types.
    pub(super) fn all() -> impl Iterator<Item = &'static Self> {
        CONTROL_UNITS.iter()
    }

    /// Returns true for the 3990 model 3, which has a cache.
    fn is_3990_model_3(&self) -> bool {
        self.unit_type == 0x3990 && self.model == 0xEC
    }

    /// Returns true for the 3990 model 6.
    pub(super) fn is_3990_model_6(&self) -> bool {
        self.unit_type == 0x3990 && self.model == 0xE9
    }

    /// Returns true if the program must select a track before it reads or writes.
    pub(super) fn needs_seek(&self) -> bool {
        self.needs_seek_before_head() || self.unit_type == 0x3880
    }

    /// Returns true if the program must select a cylinder before it selects only a head.
    pub(super) fn needs_seek_before_head(&self) -> bool {
        matches!(self.unit_type, 0x3990) || self.is_storage_server()
    }

    /// Returns true for the 2105 and the 2107, which replace the disks with an array.
    pub(super) fn is_storage_server(&self) -> bool {
        matches!(self.unit_type, 0x2105 | 0x2107)
    }

    /// Returns true if the control unit has the commands for a subsystem.
    pub(super) fn has_subsystem(&self) -> bool {
        matches!(self.unit_type, 0x3990 | 0x9343) || self.is_storage_server()
    }

    /// Returns true if the control unit has the commands `DEFINE EXTENT` and `LOCATE RECORD`.
    pub(super) fn has_extents(&self) -> bool {
        self.model & 0xC0 == 0xC0
    }

    /// Returns true if the control unit has the command `LOCATE RECORD EXTENDED`. Such a control
    /// unit does not have the commands that only old disks need.
    pub(super) fn has_extended_locate(&self) -> bool {
        self.is_3990_model_6() || self.unit_type == 0x9343 || self.is_storage_server()
    }

    /// Returns true if the program can change the operation of the cache.
    pub(super) fn has_cache_control(&self) -> bool {
        self.has_extended_locate() || self.is_3990_model_3()
    }

    /// Returns true if the control unit has the command `PREFIX`.
    pub(super) fn has_prefix(&self) -> bool {
        self.features & 0x0200_0000 != 0
    }
}

/// The properties of a disk that do not change.
pub(super) struct Properties {
    pub(super) disk_type: DiskType,
    pub(super) control_unit: &'static ControlUnitModel,
    pub(super) cylinders: u32,
    pub(super) serial: SerialNumber,
    /// The answer to the command `SENSE ID`. It is empty if the disk does not have the command.
    pub(super) identifier: Vec<u8>,
    pub(super) page: &'static CodePage,
    pub(super) line: DeviceLine,
}

impl Properties {
    /// Returns the device number. It is zero if the disk is not part of a machine.
    pub(super) fn device_number(&self) -> u16 {
        device_number(&self.line)
    }

    /// Returns the identifier of the subsystem.
    pub(super) fn subsystem(&self) -> u16 {
        self.device_number() & !(DEVICES_IN_SUBSYSTEM - 1)
    }

    /// Makes the answer to the command `SENSE ID`. The 2311 and the 2314 do not have this command.
    ///
    /// - `identifies_old_devices`: old devices also have the command.
    pub(super) fn set_identifier(&mut self, identifies_old_devices: bool) {
        let (family, unit) = (self.disk_type.family.device_type, self.control_unit);
        if matches!(family, 0x2311 | 0x2314) && !identifies_old_devices {
            return;
        }
        let device = (family, self.disk_type.model.model);
        self.identifier = identifier((unit.unit_type, unit.model), device).to_vec();
        if !unit.commands.is_empty() {
            self.identifier.push(0);
            self.identifier.extend(unit.commands.iter().flat_map(|code| code.to_be_bytes()));
        }
    }

    /// Makes the device characteristics.
    pub(super) fn characteristics(&self) -> [u8; CHARACTERISTICS_LENGTH] {
        let DiskType { family, model } = self.disk_type;
        let unit = self.control_unit;
        let primary = self.cylinders.min(model.cylinders.into());
        let alternate = self.cylinders - primary;
        // A 3380 on a 3990 has sense data with the format of a 3380.
        let is_compatible = unit.unit_type == 0x3990 && family.device_type == 0x3380;
        let mut bytes = [0; CHARACTERISTICS_LENGTH];
        let mut put = |start: usize, field: &[u8]| {
            bytes[start..start + field.len()].copy_from_slice(field);
        };
        put(0, &unit.unit_type.to_be_bytes());
        put(2, &[unit.model]);
        put(3, &family.device_type.to_be_bytes());
        put(5, &[model.model]);
        put(6, &(unit.features | u32::from(is_compatible)).to_be_bytes());
        put(10, &[DISK_CLASS, model.code]);
        put(12, &(primary as u16).to_be_bytes());
        put(14, &family.heads.to_be_bytes());
        put(16, &[family.sectors]);
        put(18, &family.track_length.to_be_bytes());
        put(20, &family.home_length.to_be_bytes());
        match family.capacity {
            Capacity::Old(_) => {}
            Capacity::One([f1, f2, f3]) => {
                put(22, &[1, f1 as u8]);
                put(24, &f2.to_be_bytes());
                put(26, &f3.to_be_bytes());
            }
            Capacity::Two([f1, f2, f3, f4, f5, f6]) => {
                put(22, &[2, f1, f2, f3, f4, f5]);
                put(48, &[f6]);
            }
        }
        if alternate > 0 {
            put(28, &(primary as u16).to_be_bytes());
            put(30, &((alternate * u32::from(family.heads)) as u16).to_be_bytes());
        }
        // The record codes for the error log, the type of the control unit, and the length of
        // the parameters.
        put(40, &[model.code, model.code, unit.code, 2]);
        put(44, &family.longest_record_zero.to_be_bytes());
        put(47, &[1]);
        put(49, &family.sector_factor.to_be_bytes());
        // The limits of the feature buffer. The operating system cannot make some data sets if
        // the lower limit is zero.
        if unit.is_3990_model_3() {
            put(51, &[0x0F, 0, 0x3F]);
        } else if unit.is_3990_model_6() {
            put(51, &[0x0F, 0, 0x7F]);
        }
        put(54, &[unit.functions]);
        // This value tells that the disk is part of an array. Then the program that prepares
        // disks does not use the commands for alternate tracks.
        put(57, &[0xFF]);
        put(60, &primary.to_be_bytes());
        bytes
    }

    /// Makes the configuration data: descriptions of the disk, of the string, of the storage
    /// director and of the subsystem.
    pub(super) fn configuration(&self) -> [u8; CONFIGURATION_LENGTH] {
        let mut bytes = [0; CONFIGURATION_LENGTH];
        let device = self.device_number();
        let [high, low] = device.to_be_bytes();
        let model =
            format!("{:04X}0{:02X}", self.disk_type.family.device_type, self.disk_type.model.model);
        let unit = format!("{:04X}0{:02X}", self.control_unit.unit_type, self.control_unit.model);
        // The description of the disk has the digit zero for each character that is not a letter
        // or a digit.
        let serial =
            self.serial.map(|digit| if digit.is_ascii_alphanumeric() { digit } else { b'0' });
        let serial = String::from_utf8_lossy(&serial);
        let nodes = [
            ([0xDC, 1, 1, 0], format!("00{model}HRCZZ{serial}"), [high, low]),
            ([0xD4, 2, 0, 0], format!("  {model}HRCZZ000000000003"), [0, 0]),
            ([0xD0, 0, 0, 0], format!("  {unit}HRCZZ000000000002"), [0, high]),
            (
                [0xF0, 0, 0, 1],
                format!("  {:04X}   HRCZZ000000000001", self.control_unit.unit_type),
                [0, 0],
            ),
        ];
        for (node, (flags, text, tag)) in bytes.chunks_mut(32).zip(nodes) {
            self.describe_node(node, flags, &text);
            node[30..].copy_from_slice(&tag);
        }
        let subsystem = self.subsystem();
        let interface = ((subsystem / DEVICES_IN_SUBSYSTEM) & 7) as u8;
        let [s0, s1] = subsystem.to_be_bytes();
        let qualifier = &mut bytes[224..];
        qualifier[0] = 0x80;
        qualifier[3] = interface;
        // The time after which an interruption is missing, in seconds.
        qualifier[6] = 30;
        qualifier[8..15].copy_from_slice(&[s0, s1, 0x80, low, low, low, interface]);
        // The protocol of the interface, the format, and the logical address.
        qualifier[17..20].copy_from_slice(&[0x80, 0x80, low]);
        bytes
    }

    /// Writes the description of a node.
    ///
    /// - `node`: the bytes to change.
    /// - `flags`: the first four bytes.
    /// - `text`: the type, the model, the manufacturer and the serial number. It has 26
    ///   characters.
    pub(super) fn describe_node(&self, node: &mut [u8], flags: [u8; 4], text: &str) {
        node[..4].copy_from_slice(&flags);
        let field = &mut node[4..30];
        field.copy_from_slice(text.as_bytes());
        self.page.encode(field);
    }

    /// Makes the status of the subsystem.
    pub(super) fn subsystem_status(&self) -> Vec<u8> {
        let is_enhanced = self.control_unit.is_3990_model_6();
        let mut bytes = vec![0; if is_enhanced { 44 } else { 40 }];
        bytes[0] = is_enhanced.into();
        bytes[1] = self.device_number() as u8;
        bytes[2] = DEVICES_IN_SUBSYSTEM as u8 - 1;
        bytes[38..40].copy_from_slice(&self.subsystem().to_be_bytes());
        bytes
    }
}
