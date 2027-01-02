// SPDX-License-Identifier: QPL-1.0
// DASDLOAD2.H  (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// Additional credits:
//      Corrections to CVOL initialization logic by Jay Maynard
//      IEBCOPY native dataset support by Ronen Tzur
//      Standardized Messages by P. Gorlinsky
// Translated to Rust from dasdload2.h and dasdutil.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Writes the blocks of a new data set.

use std::io;

use hh_devices::disk::TrackStore;
use hh_devices::disk::model::DiskFamily;
use hh_devices::disk::track::{COUNT_LENGTH, TrackBuilder};

use crate::{Position, invalid};

/// Finds the position of each block in a data set. The tracks of a real disk have gaps between
/// the records. Thus a program of the guest finds the same number of records on a track as here.
pub(crate) struct Placer {
    family: &'static DiskFamily,
    /// The position of the last block. The number of its record is zero if there is no block.
    last: Position,
    /// The number of bytes on the last track that the blocks use.
    used: u32,
    /// The number of bytes of the last track in the image.
    in_image: usize,
}

impl Placer {
    /// Starts at the first track of a data set.
    ///
    /// - `family`: the type of the disk.
    pub(crate) fn new(family: &'static DiskFamily) -> Self {
        Self { family, last: Position { track: 0, record: 0 }, used: 0, in_image: 0 }
    }

    /// Returns the position for the next block. If the block is too long for the rest of the
    /// track, this is on the next track.
    ///
    /// - `key`: the number of bytes in the key.
    /// - `data`: the number of bytes in the data.
    pub(crate) fn place(&mut self, key: usize, data: usize) -> io::Result<Position> {
        let length = u32::from(self.family.track_length);
        let space = self.family.record_space(key as u32, data as u32);
        if self.used > 0 && self.used + space.last > length {
            *self = Self {
                last: Position { track: self.last.track + 1, record: 0 },
                ..Self::new(self.family)
            };
        }
        self.in_image += COUNT_LENGTH + key + data;
        let in_image = COUNT_LENGTH + usize::from(self.family.longest_record);
        if self.used + space.last > length || self.in_image > in_image {
            return Err(invalid(format!(
                "a block of {} bytes is too long for a track",
                key + data
            )));
        }
        self.used += space.usual;
        self.last.record += 1;
        Ok(self.last)
    }

    /// Returns the number of bytes after the last block on its track.
    fn free(&self) -> u32 {
        u32::from(self.family.track_length).saturating_sub(self.used)
    }
}

/// The end of the blocks in a new data set.
#[derive(Clone, Copy)]
pub(crate) struct End {
    /// The last block.
    pub(crate) last: Position,
    /// The number of bytes after the last block on its track.
    pub(crate) free: u16,
}

/// Writes blocks to the tracks of a data set.
pub(crate) struct BlockWriter<'a> {
    disk: &'a mut dyn TrackStore,
    /// The number of the first track from the start of the disk.
    first: u32,
    /// The number of tracks that the data set can have.
    most: u32,
    placer: Placer,
    /// The last track, which the disk does not have yet.
    track: TrackBuilder,
}

impl<'a> BlockWriter<'a> {
    /// Starts a data set.
    ///
    /// - `disk`: the disk image.
    /// - `family`: the type of the disk.
    /// - `first`: the number of the first track from the start of the disk.
    /// - `most`: the number of tracks that the data set can have.
    pub(crate) fn new(
        disk: &'a mut dyn TrackStore,
        family: &'static DiskFamily,
        first: u32,
        most: u32,
    ) -> Self {
        let track = new_track(family, first);
        Self { disk, first, most, placer: Placer::new(family), track }
    }

    /// Writes a block, and returns its position.
    ///
    /// - `key`: the key, which can be empty.
    /// - `data`: the data. A block without data is the end of a file.
    pub(crate) fn write(&mut self, key: &[u8], data: &[u8]) -> io::Result<Position> {
        let before = self.placer.last.track;
        let position = self.placer.place(key.len(), data.len())?;
        if position.track >= self.most {
            return Err(invalid(format!("the data need more than {} tracks", self.most)));
        }
        if position.track != before {
            self.flush(before)?;
        }
        self.track.record(key, data);
        Ok(position)
    }

    /// Writes the last track, and returns the end of the data.
    pub(crate) fn finish(mut self) -> io::Result<End> {
        let last = self.placer.last;
        self.flush(last.track)?;
        Ok(End { last, free: self.placer.free() as u16 })
    }

    /// Writes the current track to the disk, and starts the next one.
    ///
    /// - `track`: the number of the current track in the data set.
    fn flush(&mut self, track: u32) -> io::Result<()> {
        let geometry = self.disk.geometry();
        let number = self.first + track;
        if number >= geometry.cylinders * geometry.heads {
            return Err(invalid("the disk is too small for the data sets"));
        }
        let next = new_track(self.placer.family, number + 1);
        let image = std::mem::replace(&mut self.track, next).finish(geometry.track_size);
        self.disk.write(number, &image, 0..geometry.track_size)
    }
}

/// Starts the image of a track.
///
/// - `family`: the type of the disk.
/// - `number`: the number of the track from the start of the disk.
fn new_track(family: &DiskFamily, number: u32) -> TrackBuilder {
    let heads = u32::from(family.heads);
    TrackBuilder::new((number / heads) as u16, (number % heads) as u16)
}
