// SPDX-License-Identifier: QPL-1.0
// DASDTAB.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdtab.c and dasdutil.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The disk types and their properties.

use super::header::BLOCK_LENGTH;
use super::track::{COUNT_LENGTH, END_OF_TRACK, HOME_LENGTH};

/// The properties that all models of a disk type have.
#[derive(Debug)]
pub struct DiskFamily {
    /// The number of the type, such as hexadecimal 3390.
    pub device_type: u16,
    /// The number of tracks in a cylinder.
    pub heads: u16,
    /// The data length of the longest record zero.
    pub longest_record_zero: u16,
    /// The data length of the longest record one.
    pub longest_record: u16,
    /// The number of bytes that the home address and record zero use on a track.
    pub home_length: u16,
    /// The number of bytes on a track.
    pub track_length: u16,
    /// The number of sectors on a track. It is zero if the disk cannot find the position in a
    /// track.
    pub sectors: u8,
    /// The factor to calculate the sector of a record.
    pub sector_factor: u16,
    /// The formula to calculate how many records a track can contain.
    pub capacity: Capacity,
    /// The name of the usual control unit.
    pub control_unit: &'static str,
    /// The models, from the smallest to the largest.
    pub models: &'static [DiskModel],
}

/// The formula to calculate how many records a track can contain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capacity {
    /// A formula of an old disk. The disk does not report it to the program.
    Old([u16; 4]),
    /// Formula 1, which the disk reports. It has three factors.
    One([u16; 3]),
    /// Formula 2, which the disk reports. It has six factors.
    Two([u8; 6]),
}

/// The number of bytes that a record uses on the track of a real disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordSpace {
    /// The number of bytes if more records follow on the track.
    pub usual: u32,
    /// The number of bytes if this is the last record on the track.
    pub last: u32,
}

impl DiskFamily {
    /// Returns the number of bytes in the image of a track.
    pub fn track_size(&self) -> usize {
        /// The data length of the usual record zero.
        const RECORD_ZERO: usize = 8;
        let record = COUNT_LENGTH + usize::from(self.longest_record);
        let size = HOME_LENGTH + (COUNT_LENGTH + RECORD_ZERO) + record + END_OF_TRACK.len();
        size.next_multiple_of(BLOCK_LENGTH)
    }

    /// Calculates the space for a record. An image does not contain the gaps of a real disk, but
    /// a program calculates with them.
    ///
    /// - `key`: the number of bytes in the key.
    /// - `data`: the number of bytes in the data.
    pub fn record_space(&self, key: u32, data: u32) -> RecordSpace {
        let with_key = |bytes: u32| if key == 0 { 0 } else { bytes };
        let same = |space| RecordSpace { usual: space, last: space };
        match self.capacity {
            // The disks 2311 and 2314 need a tolerance for all records other than the last one.
            Capacity::Old([key_gap, gap, factor, divisor]) if divisor != 0 => {
                let key_gap = with_key(key_gap.into());
                let tolerance = (key + data) * u32::from(factor) / u32::from(divisor);
                RecordSpace {
                    usual: tolerance + key_gap + u32::from(gap),
                    last: key + data + key_gap,
                }
            }
            Capacity::Old([key_gap, gap, ..]) => {
                same(key + data + with_key(key_gap.into()) + u32::from(gap))
            }
            Capacity::One(factors) => {
                let [unit, gap, key_gap] = factors.map(u32::from);
                same(
                    (data + gap).next_multiple_of(unit)
                        + with_key((key + key_gap).next_multiple_of(unit)),
                )
            }
            Capacity::Two(factors) => {
                let [unit, gap, key_gap, segment_gap, half_segment, end] = factors.map(u32::from);
                let field = |length: u32, gap: u32| {
                    let segments = (length + end).div_ceil(2 * half_segment);
                    (unit * gap + length + end + segment_gap * segments).next_multiple_of(unit)
                };
                same(field(data, gap) + with_key(field(key, key_gap)))
            }
        }
    }

    /// Calculates how many records of the same length a track can contain.
    ///
    /// - `key`, `data`: see [`DiskFamily::record_space`].
    pub fn records_on_track(&self, key: u32, data: u32) -> u32 {
        let space = self.record_space(key, data);
        let length = u32::from(self.track_length);
        length.checked_sub(space.last).map_or(0, |rest| rest / space.usual + 1)
    }
}

/// The properties that are different in each model.
#[derive(Debug)]
pub struct DiskModel {
    /// The names. The first name is the usual one.
    pub names: &'static [&'static str],
    /// The number of the model.
    pub model: u8,
    /// The code of the model in the device characteristics.
    pub code: u8,
    /// The number of primary cylinders.
    pub cylinders: u16,
    /// The number of cylinders that replace defective tracks.
    pub alternate_cylinders: u16,
}

/// A disk type together with one of its models.
#[derive(Clone, Copy, Debug)]
pub struct DiskType {
    /// The properties of all models.
    pub family: &'static DiskFamily,
    /// The properties of the model.
    pub model: &'static DiskModel,
}

/// Makes a list of models: the names, the model, the code, the primary cylinders and the
/// alternate cylinders.
macro_rules! models {
    ($([$($name:literal)+] $model:literal $code:literal $cylinders:literal $alternate:literal,)+) => {
        &[$(DiskModel {
            names: &[$($name),+],
            model: $model,
            code: $code,
            cylinders: $cylinders,
            alternate_cylinders: $alternate,
        },)+]
    };
}

/// All disk types. The last model of a type accepts any number of cylinders. The two models of the
/// 2305 have different tracks. Thus each of them is a family.
pub const FAMILIES: &[DiskFamily] = &[
    DiskFamily {
        device_type: 0x2305,
        heads: 8,
        longest_record_zero: 14568,
        longest_record: 14136,
        home_length: 432,
        track_length: 14568,
        sectors: 90,
        sector_factor: 0x0000,
        capacity: Capacity::Old([202, 432, 0, 0]),
        control_unit: "2835",
        models: models![
            ["2305-1" "2305"] 0x00 0x00 48 6,
        ],
    },
    DiskFamily {
        device_type: 0x2305,
        heads: 8,
        longest_record_zero: 14858,
        longest_record: 14660,
        home_length: 198,
        track_length: 14858,
        sectors: 90,
        sector_factor: 0x0000,
        capacity: Capacity::Old([91, 198, 0, 0]),
        control_unit: "2835",
        models: models![
            ["2305-2"] 0x02 0x00 96 12,
            ["2305-x"] 0x02 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x2311,
        heads: 10,
        longest_record_zero: 0,
        longest_record: 3625,
        home_length: 0,
        track_length: 3625,
        sectors: 0,
        sector_factor: 0x0000,
        capacity: Capacity::Old([20, 61, 537, 512]),
        control_unit: "2841",
        models: models![
            ["2311-1" "2311"] 0x00 0x00 200 3,
            ["2311-x"] 0x00 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x2314,
        heads: 20,
        longest_record_zero: 0,
        longest_record: 7294,
        home_length: 0,
        track_length: 7294,
        sectors: 0,
        sector_factor: 0x0000,
        capacity: Capacity::Old([45, 101, 2137, 2048]),
        control_unit: "2314",
        models: models![
            ["2314-1" "2314"] 0x00 0x00 200 3,
            ["2314-x"] 0x00 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3330,
        heads: 19,
        longest_record_zero: 13165,
        longest_record: 13030,
        home_length: 135,
        track_length: 13165,
        sectors: 128,
        sector_factor: 0x0000,
        capacity: Capacity::Old([56, 135, 0, 0]),
        control_unit: "3830",
        models: models![
            ["3330-1" "3330"] 0x01 0x00 404 7,
            ["3330-11" "3330-2"] 0x11 0x00 808 7,
            ["3330-x"] 0x11 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3340,
        heads: 12,
        longest_record_zero: 8535,
        longest_record: 8368,
        home_length: 167,
        track_length: 8535,
        sectors: 64,
        sector_factor: 0x0000,
        capacity: Capacity::Old([75, 167, 0, 0]),
        control_unit: "3830",
        models: models![
            ["3340-35" "3340-1" "3340"] 0x01 0x00 348 1,
            ["3340-70" "3340-2"] 0x02 0x00 696 2,
            ["3340-x"] 0x02 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3350,
        heads: 30,
        longest_record_zero: 19254,
        longest_record: 19069,
        home_length: 185,
        track_length: 19254,
        sectors: 128,
        sector_factor: 0x0000,
        capacity: Capacity::Old([82, 185, 0, 0]),
        control_unit: "3830",
        models: models![
            ["3350-1" "3350"] 0x00 0x00 555 5,
            ["3350-x"] 0x00 0x00 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3375,
        heads: 12,
        longest_record_zero: 36000,
        longest_record: 35616,
        home_length: 832,
        track_length: 36000,
        sectors: 196,
        sector_factor: 0x5007,
        capacity: Capacity::One([32, 384, 160]),
        control_unit: "3880",
        models: models![
            ["3375-1" "3375"] 0x02 0x0e 959 3,
            ["3375-x"] 0x02 0x0e 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3380,
        heads: 15,
        longest_record_zero: 47988,
        longest_record: 47476,
        home_length: 1088,
        track_length: 47968,
        sectors: 222,
        sector_factor: 0x5007,
        capacity: Capacity::One([32, 492, 236]),
        control_unit: "3880",
        models: models![
            ["3380-A" "3380-B" "3380-1" "3380"] 0x02 0x0e 885 1,
            ["3380-D"] 0x06 0x0e 885 1,
            ["3380-J"] 0x16 0x0e 885 1,
            ["3380-E" "3380-2"] 0x0a 0x0e 1770 2,
            ["3380-K" "3380-3"] 0x1e 0x0e 2655 3,
            ["EMC3380K+"] 0x1e 0x0e 3339 3,
            ["EMC3380K++"] 0x1e 0x0e 3993 3,
            ["3380-x"] 0x1e 0x0e 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x3390,
        heads: 15,
        longest_record_zero: 57326,
        longest_record: 56664,
        home_length: 1428,
        track_length: 58786,
        sectors: 224,
        sector_factor: 0x7708,
        capacity: Capacity::Two([34, 19, 9, 6, 116, 6]),
        control_unit: "2107",
        models: models![
            ["3390-1" "3390"] 0x02 0x26 1113 1,
            ["3390-2"] 0x06 0x27 2226 1,
            ["3390-3"] 0x0a 0x24 3339 1,
            ["3390-9"] 0x0c 0x32 10017 3,
            ["3390-27" "3390-J"] 0x0c 0x32 32760 3,
            ["3390-54" "3390-JJ"] 0x0c 0x32 65520 3,
            ["3390-x"] 0x0c 0x32 65535 0,
        ],
    },
    DiskFamily {
        device_type: 0x9345,
        heads: 15,
        longest_record_zero: 48174,
        longest_record: 46456,
        home_length: 1184,
        track_length: 48280,
        sectors: 213,
        sector_factor: 0x8b07,
        capacity: Capacity::Two([34, 18, 7, 6, 116, 6]),
        control_unit: "9343",
        models: models![
            ["9345-1" "9345"] 0x04 0x04 1440 0,
            ["9345-2"] 0x04 0x04 2156 0,
            ["9345-x"] 0x04 0x04 65535 0,
        ],
    },
];

impl DiskType {
    /// Finds the smallest model that has sufficient cylinders.
    ///
    /// - `device_type`: the number of the type, such as hexadecimal 3390.
    /// - `cylinders`: the number of cylinders, which can include the alternate cylinders.
    pub fn with_cylinders(device_type: u16, cylinders: u32) -> Option<Self> {
        let has_space = |model: &DiskModel| {
            cylinders <= u32::from(model.cylinders) + u32::from(model.alternate_cylinders)
        };
        Self::all().find(|disk| disk.family.device_type == device_type && has_space(disk.model))
    }

    /// Finds a model with its name, such as `3390-3`. Lowercase and uppercase letters are the
    /// same.
    ///
    /// - `name`: the name.
    pub fn named(name: &str) -> Option<Self> {
        Self::all()
            .find(|disk| disk.model.names.iter().any(|known| known.eq_ignore_ascii_case(name)))
    }

    /// Returns all models of all types.
    fn all() -> impl Iterator<Item = Self> {
        FAMILIES
            .iter()
            .flat_map(|family| family.models.iter().map(move |model| Self { family, model }))
    }

    /// Returns the usual name.
    pub fn name(self) -> &'static str {
        self.model.names[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_has_as_many_records_as_on_a_real_disk() {
        // The numbers of labels and of directory blocks, and the longest blocks for one and for
        // two records on a track.
        for (name, labels, directory, one, two) in [
            ("2311", 16, 10, 3625, 1740),
            ("2314", 25, 17, 7294, 3520),
            ("3330", 39, 28, 13030, 6447),
            ("3340", 22, 16, 8368, 4100),
            ("3350", 47, 36, 19069, 9442),
            ("3375", 51, 43, 35616, 17600),
            ("3380", 53, 46, 47476, 23476),
            ("3390", 50, 45, 56664, 27998),
        ] {
            let family = DiskType::named(name).unwrap().family;
            assert_eq!(family.records_on_track(44, 96), labels, "{name}");
            assert_eq!(family.records_on_track(8, 256), directory, "{name}");
            for (length, count) in [(one, 1), (two, 2)] {
                assert_eq!(family.records_on_track(0, length), count, "{name}");
                assert_eq!(family.records_on_track(0, length + 1), count - 1, "{name}");
            }
        }
    }
}
