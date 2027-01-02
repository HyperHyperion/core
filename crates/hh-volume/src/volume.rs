// SPDX-License-Identifier: QPL-1.0
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdutil.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A volume: a disk with a table of contents.

use std::io;
use std::path::Path;

use hh_devices::disk::Geometry;
use hh_devices::disk::image::{Image, Size};
use hh_devices::disk::track::{Record, records};
use hh_text::CodePage;

use crate::dataset::{Dataset, Extent};
use crate::directory::{self, Member};
use crate::{Organization, half, invalid};

/// The position of a block in a data set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    /// The number of the track, from 0.
    pub track: u32,
    /// The number of the record on the track, from 1.
    pub record: u8,
}

impl Position {
    /// The first block of a data set.
    pub const START: Self = Self { track: 0, record: 1 };
}

/// A disk with a table of contents.
pub struct Volume {
    image: Image,
    geometry: Geometry,
    /// The image of the last track.
    buffer: Vec<u8>,
    /// The number of the last track from the start of the disk.
    current: Option<u32>,
    /// The name of the volume.
    name: String,
    page: &'static CodePage,
}

impl Volume {
    /// Opens a disk.
    ///
    /// - `path`: the name of the disk image.
    /// - `shadows`: the name of the shadow files with the changes, if the disk has them.
    /// - `page`: the character sets of the host and of the guest.
    pub fn open(path: &Path, shadows: Option<&Path>, page: &'static CodePage) -> io::Result<Self> {
        let mut image = Image::open(path, shadows)?;
        let Size::Tracks(geometry) = image.size() else {
            return Err(invalid("the data sets of a disk with blocks are not available"));
        };
        let name =
            image.volume(page)?.ok_or_else(|| invalid("the disk does not have a volume label"))?;
        let buffer = vec![0; geometry.track_size];
        Ok(Self { image, geometry, buffer, current: None, name, page })
    }

    /// Returns the name of the volume.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the image of a track.
    ///
    /// - `track`: the number of the track from the start of the disk.
    fn track(&mut self, track: u32) -> io::Result<&[u8]> {
        if self.current != Some(track) {
            self.current = None;
            if track >= self.geometry.cylinders * self.geometry.heads {
                return Err(invalid("an address is after the end of the disk"));
            }
            self.image.read(track, &mut self.buffer)?;
            self.current = Some(track);
        }
        Ok(&self.buffer)
    }

    /// Returns a record of the table of contents.
    ///
    /// - `address`: two bytes with the cylinder, two bytes with the head, and the record.
    fn label(&mut self, address: [u8; 5]) -> io::Result<Record<'_>> {
        let track =
            u32::from(half(&address, 0)) * self.geometry.heads + u32::from(half(&address, 2));
        records(self.track(track)?)
            .find(|record| record.count.record == address[4])
            .ok_or_else(|| invalid("a label of the table of contents is missing"))
    }

    /// Returns the data sets in the sequence of their names.
    pub fn datasets(&mut self) -> io::Result<Vec<Dataset>> {
        /// The volume label, and the address of the table of contents in it.
        const VOLUME_LABEL: [u8; 5] = [0, 0, 0, 0, 3];
        const CONTENTS: usize = 11;
        /// The character code of `4`, which shows the label of the table of contents.
        const CONTENTS_LABEL: u8 = 0xF4;
        /// The position of the extent in the label of the table of contents.
        const CONTENTS_EXTENT: usize = 61;
        let (heads, page) = (self.geometry.heads, self.page);
        let missing = || invalid("the disk does not have a table of contents");
        let label = self.label(VOLUME_LABEL)?;
        let address =
            *label.data.get(CONTENTS..).and_then(<[u8]>::first_chunk).ok_or_else(missing)?;
        if address == [0; 5] {
            return Err(missing());
        }
        let label = self.label(address).map_err(|_| missing())?;
        let extent = (label.data.first() == Some(&CONTENTS_LABEL))
            .then(|| label.data.get(CONTENTS_EXTENT..CONTENTS_EXTENT + 10))
            .flatten()
            .and_then(|extent| Extent::from_bytes(extent, heads))
            .ok_or_else(missing)?;

        let mut found = Vec::new();
        for track in (extent.first..).take(extent.tracks as usize) {
            let labels = records(self.track(track)?);
            found.extend(
                labels.filter_map(|label| Dataset::from_label(label.key, label.data, heads, page)),
            );
        }
        let mut datasets = Vec::with_capacity(found.len());
        for (mut dataset, mut next) in found {
            /// The largest number of labels. A damaged disk can have labels in a circle.
            const MOST_LABELS: usize = 16;
            for _ in 0..MOST_LABELS {
                let Some(address) = next else { break };
                let label = self.label(address)?;
                next = dataset.add_label(label.key, label.data, heads);
            }
            datasets.push(dataset);
        }
        datasets.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(datasets)
    }

    /// Finds a data set. Lowercase and uppercase letters are the same.
    ///
    /// - `name`: the name.
    pub fn dataset(&mut self, name: &str) -> io::Result<Dataset> {
        let datasets = self.datasets()?;
        datasets.into_iter().find(|dataset| dataset.name.eq_ignore_ascii_case(name)).ok_or_else(
            || {
                let volume = self.name();
                let reason = format!("the volume {volume} does not have the data set {name}");
                io::Error::new(io::ErrorKind::NotFound, reason)
            },
        )
    }

    /// Reads the blocks of a data set or of a member, and gives their data to a function. The
    /// last block has no data, and the function does not get it.
    ///
    /// - `dataset`: the data set.
    /// - `start`: the first block.
    /// - `last`: the last block with data, if the label gives it. Blocks of old data can follow.
    /// - `take`: the function. It returns false to stop.
    fn blocks(
        &mut self,
        dataset: &Dataset,
        start: Position,
        last: Option<Position>,
        take: &mut dyn FnMut(&[u8]) -> io::Result<bool>,
    ) -> io::Result<()> {
        let mut first = start.record;
        for number in start.track.. {
            // A data set on more than one volume can have no last block.
            let Some(track) = dataset.locate(number) else { break };
            for record in records(self.track(track)?) {
                if record.count.record == 0 || record.count.record < first {
                    continue;
                }
                let position = Position { track: number, record: record.count.record };
                let is_after = last.is_some_and(|last| position > last);
                if is_after || record.count.data_length == 0 || !take(record.data)? {
                    return Ok(());
                }
            }
            first = 1;
        }
        Ok(())
    }

    /// Returns the data of a block, and the number of its track from the start of the disk.
    ///
    /// - `dataset`: the data set.
    /// - `position`: the position of the block.
    pub(crate) fn block(
        &mut self,
        dataset: &Dataset,
        position: Position,
    ) -> io::Result<(u32, Vec<u8>)> {
        let missing = || invalid("the block is not in the data set");
        let track = dataset.locate(position.track).ok_or_else(missing)?;
        let record = records(self.track(track)?)
            .find(|record| record.count.record == position.record)
            .ok_or_else(missing)?;
        Ok((track, record.data.to_vec()))
    }

    /// Reads the data of a sequential data set, and gives the data of each block to a function.
    ///
    /// - `dataset`: the data set.
    /// - `take`: the function.
    pub fn read(
        &mut self,
        dataset: &Dataset,
        take: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        match dataset.organization {
            Organization::Sequential | Organization::Direct => {
                let is_sequential = dataset.organization == Organization::Sequential;
                let last = dataset.last.filter(|_| is_sequential);
                if is_sequential && last.is_none() {
                    // No program wrote data. The tracks can contain the data of an old data set.
                    return Ok(());
                }
                self.blocks(dataset, Position::START, last, &mut |block| take(block).map(|()| true))
            }
            Organization::Partitioned => {
                Err(invalid(format!("the data set {} has members", dataset.name)))
            }
            _ => Err(invalid(format!("the data set {} is not sequential", dataset.name))),
        }
    }

    /// Reads the data of a member, and gives the data of each block to a function.
    ///
    /// - `dataset`: the data set.
    /// - `member`: the member.
    /// - `take`: the function.
    pub fn read_member(
        &mut self,
        dataset: &Dataset,
        member: &Member,
        take: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.blocks(dataset, member.start, None, &mut |block| take(block).map(|()| true))
    }

    /// Reads the directory of a partitioned data set. The members have the sequence of the
    /// directory, which is that of their names.
    ///
    /// - `dataset`: the data set.
    pub fn members(&mut self, dataset: &Dataset) -> io::Result<Vec<Member>> {
        if dataset.organization != Organization::Partitioned {
            return Err(invalid(format!("the data set {} does not have members", dataset.name)));
        }
        let (mut members, page) = (Vec::new(), self.page);
        self.blocks(dataset, Position::START, None, &mut |block| {
            directory::read_block(block, &mut members, page).map(|is_last| !is_last)
        })?;
        Ok(members)
    }
}
