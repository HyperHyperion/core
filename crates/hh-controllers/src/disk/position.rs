// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The position of the heads, and the position in the current track.

use hh_devices::disk::track::Count;

/// The last part of the track that the disk read or wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Orientation {
    /// The position in the track is not known.
    #[default]
    Unknown,
    /// The home address.
    Index,
    /// The count field of a record.
    Count,
    /// The key of a record.
    Key,
    /// The data of a record.
    Data,
    /// The end of the last record.
    End,
}

/// The position of the heads, and the position in the current track.
#[derive(Debug, Default)]
pub(super) struct Position {
    pub(super) cylinder: u32,
    pub(super) head: u32,
    pub(super) orientation: Orientation,
    /// The next byte in the image of the track.
    pub(super) offset: usize,
    /// The count field of the current record.
    pub(super) count: Count,
    /// The current record continues on the next track.
    pub(super) is_overflow: bool,
}

impl Position {
    /// Moves to the end of the current record.
    pub(super) fn skip_record(&mut self) {
        self.offset += match self.orientation {
            Orientation::Count => self.count.body_length(),
            Orientation::Key => self.count.data_length.into(),
            _ => 0,
        };
        self.orientation = Orientation::Data;
    }

    /// Forgets the position in the track. The heads stay at the same position.
    pub(super) fn forget(&mut self) {
        self.orientation = Orientation::Unknown;
        self.is_overflow = false;
    }
}
