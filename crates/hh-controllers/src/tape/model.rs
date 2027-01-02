// SPDX-License-Identifier: QPL-1.0
// TAPEDEV.C    (C) Copyright Roger Bowler, 1999-2012
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapedev.c and tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The properties of the tape drives, and the data that describe them to the program.

use super::command as code;

/// The groups of tape drives that have the same commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    /// The 3410 and the 3411.
    Small,
    /// The 3420.
    Reel,
    /// The 3422 and the 3430.
    Dense,
    /// The 8809, the 9347 and the 9348.
    Streaming,
    /// The 3480.
    Cartridge,
    /// The 3490.
    Enhanced,
    /// The 3590.
    Magstar,
}

/// What a drive needs to do a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Need {
    /// The drive must have a tape.
    Tape,
    /// The drive can be empty.
    Nothing,
    /// The command has no effect on a tape file.
    Ignored,
}

/// The features that the device characteristics contain.
pub(super) mod feature {
    /// A new tape product: bytes 19 to 29 are valid.
    pub(in super::super) const NEW_PRODUCT: u32 = 0x0100_0000;
    /// The first 10 bits of a block number are zero.
    pub(in super::super) const BLOCK_NUMBERS: u32 = 0x0000_4000;
    /// The special intercept condition.
    pub(in super::super) const INTERCEPT: u32 = 0x0000_0800;
    /// The commands for a channel path have no effect.
    pub(in super::super) const PATH_NO_OPERATION: u32 = 0x0000_0400;
    /// The program can protect a tape.
    pub(in super::super) const LOGICAL_PROTECTION: u32 = 0x0000_0200;
    /// The automatic cartridge loader.
    pub(in super::super) const LOADER: u32 = 0x0000_0080;
    /// The drive can compress data.
    pub(in super::super) const COMPACTION: u32 = 0x0000_0040;
    /// The second word: the command to read forward.
    pub(in super::super) const READ_FORWARD: u32 = 0x0080_0000;
    /// The second word: the block sizes are also for the operating system.
    pub(in super::super) const BLOCK_SIZES: u32 = 0x0010_0000;
    /// The second word: the command for the state of the medium.
    pub(in super::super) const MEDIUM_SENSE: u32 = 0x0000_0400;
}

/// The values that only the device characteristics contain.
#[derive(Debug)]
struct Characteristics {
    features: [u32; 2],
    class: u8,
    type_code: u8,
    /// The numbers for the error records of the operating system.
    records: [u8; 2],
    system_code: u8,
    /// The largest block.
    block_size: u32,
}

/// A type of tape drive.
#[derive(Debug)]
pub(super) struct Model {
    pub(super) name: &'static str,
    /// The type and the model of the drive.
    pub(super) device: (u16, u8),
    /// The type and the model of the control unit.
    pub(super) control_unit: (u16, u8),
    pub(super) family: Family,
    pub(super) sense_length: usize,
    /// The real drive rejects the command `SENSE ID`.
    pub(super) is_old: bool,
    characteristics: Option<Characteristics>,
}

/// The functions that the 3480 and the 3490 have.
const CARTRIDGE_FEATURES: u32 = feature::LOGICAL_PROTECTION | feature::LOADER | feature::COMPACTION;
/// The characteristics of the 3480. The 3490 has different numbers for the error records.
const CARTRIDGE: Characteristics = Characteristics {
    features: [CARTRIDGE_FEATURES, 0],
    class: 0x80,
    type_code: 0x80,
    records: [0x41, 0x80],
    system_code: 0,
    block_size: 0xFFFF,
};

/// Makes the description of a drive that has no device characteristics.
///
/// - `name`: the name of the type.
/// - `device`: the type and the model of the drive.
/// - `control_unit`: the type and the model of the control unit.
/// - `family`: the group of the drive.
/// - `sense_length`: the number of sense bytes.
const fn simple(
    name: &'static str,
    device: (u16, u8),
    control_unit: (u16, u8),
    family: Family,
    sense_length: usize,
) -> Model {
    let is_old = matches!(device.0, 0x3410 | 0x3411 | 0x3420 | 0x8809);
    Model { name, device, control_unit, family, sense_length, is_old, characteristics: None }
}

/// All types of tape drives.
const MODELS: [Model; 11] = [
    simple("3410", (0x3410, 0x01), (0x3115, 0x01), Family::Small, 9),
    simple("3411", (0x3411, 0x01), (0x3115, 0x01), Family::Small, 9),
    simple("3420", (0x3420, 0x06), (0x3803, 0x02), Family::Reel, 24),
    simple("3422", (0x3422, 0x01), (0x3422, 0x01), Family::Dense, 24),
    simple("3430", (0x3430, 0x01), (0x3422, 0x01), Family::Dense, 24),
    simple("8809", (0x8809, 0x01), (0x8809, 0x01), Family::Streaming, 32),
    simple("9347", (0x9347, 0x01), (0x9347, 0x01), Family::Streaming, 32),
    simple("9348", (0x9348, 0x01), (0x9348, 0x01), Family::Streaming, 32),
    Model {
        characteristics: Some(CARTRIDGE),
        ..simple("3480", (0x3480, 0x31), (0x3480, 0x31), Family::Cartridge, 24)
    },
    Model {
        characteristics: Some(Characteristics { records: [0x42, 0x81], ..CARTRIDGE }),
        ..simple("3490", (0x3490, 0x50), (0x3490, 0x50), Family::Enhanced, 32)
    },
    Model {
        characteristics: Some(Characteristics {
            features: [
                CARTRIDGE_FEATURES
                    | feature::NEW_PRODUCT
                    | feature::BLOCK_NUMBERS
                    | feature::INTERCEPT
                    | feature::PATH_NO_OPERATION,
                feature::READ_FORWARD | feature::BLOCK_SIZES | feature::MEDIUM_SENSE,
            ],
            class: 0,
            type_code: 0,
            records: [0x46, 0x83],
            system_code: 0x80,
            block_size: 0x4_0000,
        }),
        ..simple("3590", (0x3590, 0x60), (0x3590, 0x11), Family::Magstar, 32)
    },
];

/// The names of all types.
pub(super) const NAMES: [&str; MODELS.len()] = {
    let mut names = [""; MODELS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = MODELS[index].name;
        index += 1;
    }
    names
};

impl Model {
    /// Finds a type.
    ///
    /// - `name`: one of [`NAMES`].
    pub(super) fn named(name: &str) -> Option<&'static Self> {
        static ALL: &[Model] = &MODELS;
        ALL.iter().find(|model| model.name == name)
    }

    /// Returns true if the drive uses cartridges. Such a drive has a display.
    pub(super) fn uses_cartridges(&self) -> bool {
        self.characteristics.is_some()
    }

    /// Returns true if the drive has a feature of the first word in the device characteristics.
    ///
    /// - `feature`: the bit of the feature.
    pub(super) fn has_feature(&self, feature: u32) -> bool {
        self.characteristics.as_ref().is_some_and(|other| other.features[0] & feature != 0)
    }

    /// Returns what the drive needs to do a command. It is `None` if the drive does not have the
    /// command.
    ///
    /// - `command`: the command code.
    pub(super) fn need(&self, command: u8) -> Option<Need> {
        use Family::{Cartridge, Dense, Enhanced, Magstar, Reel, Small, Streaming};
        let is_cartridge = self.uses_cartridges();
        let family = self.family;
        // The commands of the newest drives.
        let has_subsystem = matches!(family, Enhanced | Magstar);
        let need = match command {
            code::SENSE | code::SENSE_IDENTIFIER => Need::Nothing,
            code::WRITE
            | code::READ
            | code::NO_OPERATION
            | code::REWIND
            | code::READ_BACKWARD
            | code::REWIND_UNLOAD
            | code::ERASE_GAP
            | code::WRITE_MARK
            | code::BACKWARD_BLOCK
            | code::BACKWARD_FILE
            | code::FORWARD_BLOCK
            | code::FORWARD_FILE
            | code::ERASE_ALL => Need::Tape,
            code::READ_BUFFER | code::READ_BLOCK_NUMBER | code::SYNCHRONIZE | code::LOCATE
                if is_cartridge =>
            {
                Need::Tape
            }
            code::READ_LOG
            | code::SENSE_PATH_GROUP
            | code::READ_CHARACTERISTICS
            | code::SUBSYSTEM_FUNCTION
            | code::LOAD_DISPLAY
            | code::SET_PATH_GROUP
            | code::ASSIGN
            | code::WRITE_IMMEDIATELY
            | code::UNASSIGN
            | code::SET_MODE
            | code::CONTROL_ACCESS
                if is_cartridge =>
            {
                Need::Nothing
            }
            code::SUSPEND_RECONNECTION if has_subsystem => Need::Nothing,
            code::SUSPEND_RECONNECTION if family == Cartridge => Need::Ignored,
            code::READ_SUBSYSTEM_DATA | code::READ_MESSAGE | code::READ_CONFIGURATION
                if has_subsystem =>
            {
                Need::Nothing
            }
            code::READ_FORWARD | code::READ_PREVIOUS if family == Magstar => Need::Tape,
            code::MEDIUM_SENSE if family == Magstar => Need::Nothing,
            code::MODE_SENSE if family == Magstar => Need::Ignored,
            code::TEST if is_cartridge => Need::Ignored,
            code::READ_AND_RESET_LOG if family == Streaming => Need::Nothing,
            // The commands that select the density and the number of the tracks.
            0x13 | 0x23 | 0x2B | 0x33 | 0x3B | 0x53 | 0x63 | 0x6B | 0x73 | 0x7B | 0x93 | 0xA3
            | 0xAB | 0xB3 | 0xBB
                if family != Dense =>
            {
                Need::Ignored
            }
            code::WRITE_IMMEDIATELY | 0xEB => Need::Ignored,
            0xCB if !matches!(family, Dense | Enhanced) => Need::Ignored,
            0xD3 if family != Small => Need::Ignored,
            0xD4 | 0xF4 if matches!(family, Reel | Dense | Streaming) => Need::Ignored,
            _ => return None,
        };
        // The cartridge drives do not have the last mode command.
        (!(is_cartridge && command == 0xEB)).then_some(need)
    }

    /// Returns true if a command does not move data.
    ///
    /// - `command`: the command code.
    pub(super) fn is_immediate(&self, command: u8) -> bool {
        command & 0x03 == 0x03
            && !matches!(
                command,
                code::LOCATE
                    | code::SUBSYSTEM_FUNCTION
                    | code::LOAD_DISPLAY
                    | code::SET_PATH_GROUP
                    | code::ASSIGN
                    | code::UNASSIGN
                    | code::SET_MODE
                    | code::CONTROL_ACCESS
            )
            && !(self.family == Family::Magstar && matches!(command, 0xCB | code::MODE_SENSE))
    }

    /// Makes the device characteristics. They are empty if the drive does not have them.
    pub(super) fn characteristics(&self) -> Vec<u8> {
        let Some(values) = &self.characteristics else { return Vec::new() };
        let mut bytes = vec![0; 64];
        let mut put = |position: usize, data: &[u8]| {
            bytes[position..position + data.len()].copy_from_slice(data);
        };
        // The new tape products have the types at two positions.
        for position in [0, 24] {
            put(position, &self.control_unit.0.to_be_bytes());
            put(position + 2, &[self.control_unit.1]);
            put(position + 3, &self.device.0.to_be_bytes());
            put(position + 5, &[self.device.1]);
        }
        put(6, &values.features[0].to_be_bytes());
        put(10, &[values.class, values.type_code]);
        put(12, &values.features[1].to_be_bytes());
        put(40, &values.records);
        put(42, &[values.system_code]);
        put(43, &values.block_size.to_be_bytes());
        put(47, &values.block_size.to_be_bytes());
        bytes
    }

    /// Makes the configuration data, which identify the drive and the control unit.
    ///
    /// - `number`: the device number.
    pub(super) fn configuration(&self, number: u16) -> Vec<u8> {
        /// The type, the model, the manufacturer and the factory of a 3490, in EBCDIC.
        const NAME: [u8; 14] =
            [0xF0, 0xF0, 0xF3, 0xF4, 0xF9, 0xF0, 0xC3, 0xF1, 0xF0, 0xC8, 0xD9, 0xC3, 0xE9, 0xE9];
        let mut bytes = vec![0; 160];
        // The descriptors of the drive, of the control unit and of the subsystem.
        for (position, start) in
            [(0, [0xCC, 1, 2, 0]), (32, [0xC4, 2, 0, 0]), (96, [0xEC, 0, 0, 0])]
        {
            let descriptor: &mut [u8] = &mut bytes[position..position + 32];
            descriptor[..4].copy_from_slice(&start);
            descriptor[4..18].copy_from_slice(&NAME);
            descriptor[18..30].fill(0xF0);
            if self.family == Family::Magstar {
                let is_control_unit = position == 32;
                descriptor[7..9].copy_from_slice(&[0xF5, 0xF9]);
                descriptor[10..13].copy_from_slice(if is_control_unit {
                    &[0xC1, 0xF5, 0xF0]
                } else {
                    &[0xC2, 0xF1, 0xC1]
                });
            }
        }
        let address = number as u8 & 0x0F;
        bytes[31] = address;
        bytes[128..132].copy_from_slice(&[0x80, 0x80, 0x00, 0x80]);
        bytes[136] = (address > 7).into();
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a letter for each type of drive that has a command: `T` if the drive needs a tape,
    /// `N` if it needs nothing, and `I` if it ignores the command.
    ///
    /// - `command`: the command code.
    fn needs(command: u8) -> String {
        let names = ["3410", "3420", "3422", "3430", "3480", "3490", "3590", "9347"];
        let letter = |name| match Model::named(name).unwrap().need(command) {
            Some(Need::Tape) => 'T',
            Some(Need::Nothing) => 'N',
            Some(Need::Ignored) => 'I',
            None => '-',
        };
        names.into_iter().map(letter).collect()
    }

    #[test]
    fn each_drive_has_its_commands() {
        let all = [
            (0x00, "----III-"),
            (0x01, "TTTTTTTT"),
            (0x06, "------T-"),
            (0x0A, "------T-"),
            (0x12, "----TTT-"),
            (0x13, "II--IIII"),
            (0x24, "----NNN-"),
            (0x3E, "-----NN-"),
            (0x4F, "----TTT-"),
            (0x5B, "----INN-"),
            (0x73, "II--IIII"),
            (0x77, "----NNN-"),
            (0x97, "TTTTTTTT"),
            (0xA4, "-------N"),
            (0xC2, "------N-"),
            (0xC3, "IIIINNNI"),
            (0xCB, "II--I-II"),
            (0xCF, "------I-"),
            (0xD3, "-IIIIIII"),
            (0xD4, "-III---I"),
            (0xE4, "NNNNNNNN"),
            (0xEB, "IIII---I"),
            (0xFA, "-----NN-"),
            (0xFF, "--------"),
        ];
        for (command, expected) in all {
            assert_eq!(needs(command), expected, "{command:02X}");
        }
    }

    #[test]
    fn the_characteristics_have_the_types_at_two_positions() {
        let bytes = Model::named("3590").unwrap().characteristics();
        assert_eq!(bytes[..6], [0x35, 0x90, 0x11, 0x35, 0x90, 0x60]);
        assert_eq!(bytes[24..30], bytes[..6]);
        assert_eq!(bytes[6..10], [0x01, 0x00, 0x4E, 0xC0]);
        assert_eq!(bytes[43..47], [0, 4, 0, 0]);
        assert!(Model::named("3420").unwrap().characteristics().is_empty());
    }
}
