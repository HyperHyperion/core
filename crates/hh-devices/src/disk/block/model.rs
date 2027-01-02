// SPDX-License-Identifier: QPL-1.0
// DASDTAB.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from dasdtab.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The models of the disks with blocks.

/// A model of a disk with blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockModel {
    /// The names, such as `3370-A1`.
    pub names: &'static [&'static str],
    /// The number of the device type, such as hexadecimal 3370.
    pub device_type: u16,
    /// The code of the type in the device characteristics.
    pub code: u8,
    /// The model number.
    pub model: u8,
    /// The number of blocks that pass the heads in one turn of the disk.
    pub turn_blocks: u32,
    /// The number of blocks that the disk can read without a movement of the heads.
    pub position_blocks: u32,
    /// The usual number of blocks.
    pub blocks: u32,
    /// The type of the control unit.
    pub control_unit: u16,
}

/// Makes a model.
///
/// - `names`: the names.
/// - `device_type` and `control_unit`: the types.
/// - `code` and `model`: the numbers that identify the model.
/// - `blocks`: the number of blocks in one turn, at one position of the heads, and on the disk.
const fn model(
    names: &'static [&'static str],
    (device_type, control_unit): (u16, u16),
    (code, model): (u8, u8),
    (turn_blocks, position_blocks, blocks): (u32, u32, u32),
) -> BlockModel {
    BlockModel {
        names,
        device_type,
        code,
        model,
        turn_blocks,
        position_blocks,
        blocks,
        control_unit,
    }
}

/// The models. For a disk with a type and a size, the first sufficient model of the type applies.
/// The last model of a type is also the model of a disk that is larger.
const MODELS: [BlockModel; 12] = [
    model(&["3310", "3310-1"], (0x3310, 0x4331), (0x01, 0x01), (32, 352, 125_664)),
    model(
        &["3370", "3370-1", "3370-A1", "3370-B1"],
        (0x3370, 0x3880),
        (0x02, 0x00),
        (62, 744, 558_000),
    ),
    model(&["3370-2", "3370-A2", "3370-B2"], (0x3370, 0x3880), (0x05, 0x04), (62, 744, 712_752)),
    model(&["9313", "9313-1"], (0x9313, 0x6310), (0x08, 0x00), (96, 480, 246_240)),
    model(
        &["9332", "9332-1", "9332-200", "9332-400"],
        (0x9332, 0x6310),
        (0x07, 0x00),
        (73, 292, 360_036),
    ),
    model(&["9332-600"], (0x9332, 0x6310), (0x07, 0x01), (73, 292, 554_800)),
    model(&["9335", "9335-1"], (0x9335, 0x6310), (0x06, 0x01), (71, 426, 804_714)),
    model(&["9336", "9336-1", "9336-10"], (0x9336, 0x6310), (0x11, 0x00), (63, 315, 920_115)),
    model(&["9336-20", "9336-25"], (0x9336, 0x6310), (0x11, 0x10), (111, 777, 1_672_881)),
    model(&["0671", "0671-1"], (0x0671, 0x6310), (0x12, 0x00), (63, 504, 574_560)),
    model(&["0671-08"], (0x0671, 0x6310), (0x12, 0x08), (63, 504, 513_072)),
    model(&["0671-04"], (0x0671, 0x6310), (0x12, 0x04), (63, 504, 624_456)),
];

impl BlockModel {
    /// Finds the first model that has sufficient blocks. If a disk is larger than all models of
    /// its type, this is the largest model. The result is `None` if the type does not exist.
    ///
    /// - `device_type`: the number of the type.
    /// - `blocks`: the number of blocks.
    pub fn with_blocks(device_type: u16, blocks: u32) -> Option<&'static Self> {
        let mut models = MODELS.iter().filter(|model| model.device_type == device_type);
        let largest = models.clone().next_back();
        models.find(|model| blocks <= model.blocks).or(largest)
    }

    /// Finds a model by its name. Lowercase and uppercase letters are the same.
    ///
    /// - `name`: the name, such as `9336-20`.
    pub fn named(name: &str) -> Option<&'static Self> {
        MODELS.iter().find(|model| model.names.iter().any(|known| known.eq_ignore_ascii_case(name)))
    }
}
