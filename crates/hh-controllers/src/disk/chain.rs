// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The information that the control unit keeps from one command of a channel program to the next
//! one.

use hh_devices::disk::Geometry;

use super::command;

/// A cylinder and a head.
pub(super) type TrackAddress = (u32, u32);

/// Reads a cylinder and a head.
///
/// - `bytes`: the four bytes.
pub(super) fn track_address(bytes: [u8; 4]) -> TrackAddress {
    let [c0, c1, h0, h1] = bytes;
    (u16::from_be_bytes([c0, c1]).into(), u16::from_be_bytes([h0, h1]).into())
}

/// The tracks that the channel program can use.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extent {
    pub(super) first: TrackAddress,
    pub(super) last: TrackAddress,
}

impl Extent {
    /// Returns true if the extent contains a track.
    ///
    /// - `track`: the track.
    pub(super) fn contains(&self, track: TrackAddress) -> bool {
        (self.first..=self.last).contains(&track)
    }
}

/// The file mask, which tells the disk what the channel program can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FileMask(u8);

impl FileMask {
    /// The bits for writes.
    const WRITES: u8 = 0xC0;
    /// The bits for seeks.
    const SEEKS: u8 = 0x18;
    /// The program can use diagnostic commands.
    const DIAGNOSTIC: u8 = 0x04;
    /// The program is a program that prepares disks.
    const SUPPORT: u8 = 0x02;
    /// The bit that must be zero.
    const RESERVED: u8 = 0x20;

    /// Makes a file mask. The result is `None` if it is not correct.
    ///
    /// - `mask`: the byte from the program.
    /// - `is_storage_server`: the control unit is a 2105 or a 2107.
    pub(super) fn new(mask: u8, is_storage_server: bool) -> Option<Self> {
        if mask & Self::RESERVED != 0 {
            return None;
        }
        // A storage server does not permit diagnostic commands.
        if is_storage_server && mask & Self::DIAGNOSTIC != 0 {
            return (mask & Self::SUPPORT != 0).then_some(Self(mask & !Self::DIAGNOSTIC));
        }
        Some(Self(mask))
    }

    /// Returns true if the program can write all parts of a track.
    pub(super) fn permits_all_writes(self) -> bool {
        self.0 & Self::WRITES == 0xC0
    }

    /// Returns true if the program can write records other than record zero.
    pub(super) fn permits_records(self) -> bool {
        self.permits_all_writes() || self.0 & Self::WRITES == 0
    }

    /// Returns true if the program can write.
    pub(super) fn permits_data(self) -> bool {
        self.0 & Self::WRITES != 0x40
    }

    /// Returns true if the program can use a seek command.
    ///
    /// - `code`: the command code.
    pub(super) fn permits_seek(self, code: u8) -> bool {
        let seeks = self.0 & Self::SEEKS;
        match code {
            command::SEEK_HEAD => seeks != 0x18,
            command::SEEK_CYLINDER => seeks <= 0x08,
            _ => seeks == 0,
        }
    }

    /// Returns true if a command can continue on the next track.
    pub(super) fn permits_next_track(self) -> bool {
        self.permits_seek(command::SEEK_HEAD)
    }

    /// Returns true if the program can only use the usual commands.
    pub(super) fn is_usual(self) -> bool {
        self.0 & (Self::DIAGNOSTIC | Self::SUPPORT) == 0
    }

    /// Returns true if the program can use diagnostic commands.
    ///
    /// - `is_exclusive`: the bit for programs that prepare disks must be zero.
    pub(super) fn permits_diagnostics(self, is_exclusive: bool) -> bool {
        self.0 & Self::DIAGNOSTIC != 0 && !(is_exclusive && self.0 & Self::SUPPORT != 0)
    }
}

/// The part of the track that the channel program found or wrote. It permits a write command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Anchor {
    /// The program did not find a part.
    #[default]
    None,
    /// The home address.
    Home,
    /// The identification of a record.
    Identifier,
    /// The key of a record.
    Key,
    /// A record that the program wrote.
    Record,
}

impl Anchor {
    /// Returns the part after a command. Most commands remove it.
    ///
    /// - `code`: the command code.
    pub(super) fn after(self, code: u8) -> Self {
        let base = command::base(code);
        let moves_data = matches!(base, command::READ_DATA | command::WRITE_DATA);
        let stays = match self {
            Self::None => true,
            Self::Home => matches!(base, command::SEARCH_HOME | command::WRITE_HOME),
            Self::Identifier => {
                moves_data
                    || matches!(
                        base,
                        command::SEARCH_ID_EQUAL
                            | command::READ_KEY_AND_DATA
                            | command::WRITE_KEY_AND_DATA
                    )
            }
            Self::Key => moves_data || base == command::SEARCH_KEY_EQUAL,
            Self::Record => matches!(code, command::WRITE_RECORD_ZERO | command::WRITE_RECORD),
        };
        if stays { self } else { Self::None }
    }
}

/// The commands that the control unit accepts after the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Follower {
    /// Each command.
    #[default]
    Any,
    /// No command.
    Nothing,
    /// A command that prepares subsystem data.
    SubsystemFunction,
    /// The command that reads a message.
    Message,
}

/// The codes of the operations in a locate command.
pub(super) mod operation {
    pub(in super::super) const ORIENT: u8 = 0x00;
    pub(in super::super) const WRITE: u8 = 0x01;
    pub(in super::super) const FORMAT: u8 = 0x03;
    pub(in super::super) const READ_DATA: u8 = 0x06;
    pub(in super::super) const WRITE_ANY: u8 = 0x09;
    pub(in super::super) const READ_ANY: u8 = 0x0A;
    pub(in super::super) const WRITE_TRACK: u8 = 0x0B;
    pub(in super::super) const READ_TRACKS: u8 = 0x0C;
    pub(in super::super) const READ_TRACK_SET: u8 = 0x0E;
    pub(in super::super) const READ: u8 = 0x16;
    /// The code is in a different byte.
    pub(in super::super) const EXTENDED: u8 = 0x3F;
}

/// The part of the track at which a locate record domain starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Start {
    /// The count field of a record.
    #[default]
    Count,
    /// The home address.
    Home,
    /// The data of a record.
    Data,
    /// The index.
    Index,
}

/// The commands after a locate command. The locate command tells the control unit what they do.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Domain {
    /// The number of commands that the program must still do. There is no domain if it is zero.
    pub(super) remaining: u8,
    /// The code of the operation. See [`operation`].
    pub(super) operation: u8,
    pub(super) start: Start,
    /// The program can read a count field after the last record.
    pub(super) reads_count_last: bool,
    /// The number of data bytes in each record.
    pub(super) length: u16,
    /// The tracks to read. The first bit is for the next track. It is zero if the program reads
    /// consecutive tracks.
    pub(super) track_set: u16,
    /// The track of the first count field that the program read.
    pub(super) first_count: Option<TrackAddress>,
}

impl Domain {
    /// Returns true if a command is part of the domain.
    pub(super) fn is_active(&self) -> bool {
        self.remaining > 0
    }

    /// Returns true if the program can use data of a record with one of the operations. Without a
    /// domain, the result is true.
    ///
    /// - `operations`: the codes of the operations.
    pub(super) fn permits(&self, operations: &[u8]) -> bool {
        !self.is_active() || operations.contains(&self.operation)
    }

    /// Returns true if the current command writes the last record of the domain.
    pub(super) fn is_last_write(&self) -> bool {
        self.remaining == if self.reads_count_last { 2 } else { 1 }
    }
}

/// The information about the current channel program.
#[derive(Debug)]
pub(super) struct Chain {
    /// The number of commands before the current one.
    pub(super) commands: u32,
    /// The program selected a track.
    pub(super) has_track: bool,
    /// The program read the initial program.
    pub(super) has_initial_program: bool,
    pub(super) extent: Extent,
    /// The program defined the extent.
    pub(super) has_extent: bool,
    pub(super) mask: FileMask,
    /// The program set the file mask without an extent.
    pub(super) has_mask: bool,
    /// The attributes of the extent.
    pub(super) attributes: u8,
    /// The size of the largest block in the extent.
    pub(super) block_size: u16,
    /// The search passed the index of the track.
    pub(super) has_passed_index: bool,
    pub(super) anchor: Anchor,
    pub(super) follower: Follower,
    pub(super) domain: Domain,
    /// The data for the command `READ SUBSYSTEM DATA`.
    pub(super) prepared: Vec<u8>,
}

impl Chain {
    /// Starts a channel program. It can use all tracks.
    ///
    /// - `geometry`: the dimensions of the disk.
    pub(super) fn new(geometry: Geometry) -> Self {
        let last = (geometry.cylinders - 1, geometry.heads - 1);
        Self {
            commands: 0,
            has_track: false,
            has_initial_program: false,
            extent: Extent { first: (0, 0), last },
            has_extent: false,
            mask: FileMask::default(),
            has_mask: false,
            attributes: 0,
            block_size: 0,
            has_passed_index: false,
            anchor: Anchor::None,
            follower: Follower::Any,
            domain: Domain::default(),
            prepared: Vec::new(),
        }
    }

    /// Returns true if the data of a record can have a length that is not in the locate command.
    pub(super) fn converts_lengths(&self) -> bool {
        self.attributes & 0x20 != 0
    }
}
