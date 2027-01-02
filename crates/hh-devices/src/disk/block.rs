// SPDX-License-Identifier: QPL-1.0
// FBADASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from fbadasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The disks that have blocks of the same length, and not tracks.
//!
//! An image that is not compressed contains only the blocks. It can also be a part of a larger
//! file or of a real disk. A compressed image uses the same format as the disks with tracks.
//!
//! In the storage of the program, some consecutive blocks are one group. A group has the form of
//! a track: the home address contains the number of the group, and the blocks follow. Thus
//! [`BlockDisk`] can use the functions of [`Disk`].

mod model;
#[cfg(test)]
mod tests;

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use hh_host::file::{read_at, write_at};

use super::compressed::CompressedImage;
pub use super::header::BLOCK_LENGTH;
use super::header::{GROUP_BLOCKS, Kind, Medium, VolumeHeader, has_header, random_serial};
use super::shared::RemoteStore;
use super::track::{HOME_LENGTH, home_address};
use super::{Access, Compression, Disk, DiskError, Geometry, SerialNumber, TrackStore, invalid};
pub use model::BlockModel;

/// The number of groups for which the first two bytes of the group number are the same. They
/// have the position of the cylinder in the home address.
pub(super) const GROUPS_IN_CYLINDER: u32 = 0x1_0000;
/// The number of blocks in a group of an image that is not compressed. A program often reads
/// 4096 bytes.
const PLAIN_GROUP_BLOCKS: u32 = 8;

/// Returns the dimensions of a disk with blocks, as if its groups are tracks.
///
/// - `blocks`: the number of blocks.
/// - `group_blocks`: the number of blocks in a group.
pub(super) fn geometry(blocks: u32, group_blocks: u32) -> Geometry {
    Geometry {
        cylinders: blocks.div_ceil(group_blocks).div_ceil(GROUPS_IN_CYLINDER),
        heads: GROUPS_IN_CYLINDER,
        track_size: HOME_LENGTH + group_blocks as usize * BLOCK_LENGTH,
    }
}

/// The part of a file that contains a disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    /// The number of blocks before the disk.
    pub start: u32,
    /// The number of blocks of the disk. If it is `None`, the disk uses the rest of the file.
    pub blocks: Option<u32>,
}

/// A disk image that contains only blocks.
struct PlainImage {
    file: File,
    /// The position of the disk in the file.
    start: u64,
    blocks: u32,
}

impl PlainImage {
    /// Opens a disk image.
    ///
    /// - `path`: the name of the file.
    /// - `part`: the part of the file.
    /// - `access`: what the program can do with the disk.
    fn open(path: &Path, part: Part, access: Access) -> io::Result<Self> {
        let is_writable = access == Access::ReadWrite;
        let mut file = OpenOptions::new().read(true).write(is_writable).open(path)?;
        // The size in the metadata is zero if the file is a real disk. Thus find the end.
        let in_file = file.seek(SeekFrom::End(0))? / BLOCK_LENGTH as u64;
        let rest = in_file.saturating_sub(part.start.into()).min(i32::MAX as u64) as u32;
        let blocks = part.blocks.unwrap_or(rest);
        if blocks == 0 || blocks > rest {
            return Err(invalid(format!("the file has only {in_file} blocks")));
        }
        Ok(Self { file, start: u64::from(part.start) * BLOCK_LENGTH as u64, blocks })
    }

    /// Returns the position of a group in the file, and its number of bytes. The last group can
    /// be shorter.
    ///
    /// - `group`: the number of the group.
    fn locate(&self, group: u32) -> (u64, usize) {
        let first = group * PLAIN_GROUP_BLOCKS;
        let blocks = self.blocks.saturating_sub(first).min(PLAIN_GROUP_BLOCKS);
        let position = self.start + u64::from(first) * BLOCK_LENGTH as u64;
        (position, blocks as usize * BLOCK_LENGTH)
    }
}

impl TrackStore for PlainImage {
    fn geometry(&self) -> Geometry {
        geometry(self.blocks, PLAIN_GROUP_BLOCKS)
    }

    fn serial(&self) -> SerialNumber {
        random_serial()
    }

    fn file_count(&self) -> usize {
        1
    }

    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()> {
        let (position, length) = self.locate(track);
        let (home, blocks) = image.split_at_mut(HOME_LENGTH);
        home.copy_from_slice(&home_address(track / GROUPS_IN_CYLINDER, track % GROUPS_IN_CYLINDER));
        let (blocks, rest) = blocks.split_at_mut(length);
        rest.fill(0);
        read_at(&self.file, blocks, position)
    }

    fn write(&mut self, track: u32, image: &[u8], changed: Range<usize>) -> io::Result<()> {
        let (position, _) = self.locate(track);
        let offset = (changed.start - HOME_LENGTH) as u64;
        write_at(&self.file, &image[changed], position + offset)
    }
}

/// The image of a disk with blocks.
pub struct BlockImage {
    /// The disk image. Its tracks are groups of blocks.
    pub store: Box<dyn TrackStore>,
    /// The number of blocks.
    pub blocks: u32,
    /// The number of blocks in a group.
    pub group_blocks: u32,
    /// What a program can do with the disk.
    pub access: Access,
}

/// A disk with blocks.
pub struct BlockDisk {
    disk: Disk,
    blocks: u32,
    /// The number of blocks in a group.
    group_blocks: u32,
}

impl BlockImage {
    /// Opens a disk image.
    ///
    /// - `path`: the name of the file.
    /// - `shadows`: the name of the shadow files. See [`open`](super::open).
    /// - `access`: what the program can do with the file. See [`open`](super::open).
    /// - `part`: the part of the file that contains the disk. A compressed image has only the
    ///   default value.
    pub fn open(
        path: &Path,
        shadows: Option<&Path>,
        access: Access,
        part: Part,
    ) -> io::Result<Self> {
        if !has_header(path)? {
            if shadows.is_some() {
                return Err(invalid("only a compressed disk image can have shadow files"));
            }
            let image = PlainImage::open(path, part, access)?;
            let (blocks, group_blocks) = (image.blocks, PLAIN_GROUP_BLOCKS);
            return Ok(Self { store: Box::new(image), blocks, group_blocks, access });
        }
        let header = VolumeHeader::read(path)?;
        if header.medium != Medium::Blocks {
            return Err(invalid("the disk has tracks, and not blocks"));
        }
        if header.kind != Kind::Compressed {
            return Err(invalid("the file contains only the changes of a disk image"));
        }
        if part != Part::default() {
            return Err(invalid("a compressed disk image cannot be a part of a file"));
        }
        let image = CompressedImage::open(path, &header, shadows, access)?;
        let access = access.with_shadows(shadows.is_some());
        let (blocks, group_blocks) = (image.size(), GROUP_BLOCKS);
        Ok(Self { store: Box::new(image), blocks, group_blocks, access })
    }

    /// Makes the image from the disk of a different emulator.
    ///
    /// - `store`: the disk.
    /// - `blocks`: the number of blocks.
    /// - `access`: what a program can do with the disk.
    pub fn remote(store: RemoteStore, blocks: u32, access: Access) -> Self {
        Self { store: Box::new(store), blocks, group_blocks: GROUP_BLOCKS, access }
    }
}

impl BlockDisk {
    /// Makes a disk.
    ///
    /// - `image`: the disk image.
    pub fn new(image: BlockImage) -> Self {
        let BlockImage { store, blocks, group_blocks, access } = image;
        Self { disk: Disk::new(store, access), blocks, group_blocks }
    }

    /// Opens a disk image. See [`BlockImage::open`] for the parameters.
    pub fn open(
        path: &Path,
        shadows: Option<&Path>,
        access: Access,
        part: Part,
    ) -> io::Result<Self> {
        BlockImage::open(path, shadows, access, part).map(Self::new)
    }

    /// Returns the disk. Its tracks are groups of blocks.
    pub fn disk(&mut self) -> &mut Disk {
        &mut self.disk
    }

    /// Returns the number of blocks in a group.
    pub(super) fn group_blocks(&self) -> u32 {
        self.group_blocks
    }

    /// Returns the number of blocks.
    pub fn blocks(&self) -> u32 {
        self.blocks
    }

    /// Returns what the program can do with the disk.
    pub fn access(&self) -> Access {
        self.disk.access()
    }

    /// Returns the number of files that contain the disk.
    pub fn file_count(&self) -> usize {
        self.disk.store().file_count()
    }

    /// Returns the compression method. It is `None` if the image contains only the blocks.
    pub fn compression(&self) -> Option<Compression> {
        self.disk.store().compression()
    }

    /// Reads blocks. The result has one block or more, but it can be shorter than the request.
    ///
    /// - `first`: the number of the first block.
    /// - `most`: the largest number of blocks to read.
    pub fn read(&mut self, first: u32, most: u32) -> Result<&[u8], DiskError> {
        let part = self.select(first, most)?;
        Ok(&self.disk.track()[part])
    }

    /// Returns the data of blocks, to change them. The result has one block or more, but it can
    /// be shorter than the request.
    ///
    /// - `first`: the number of the first block.
    /// - `most`: the largest number of blocks to change.
    pub fn change(&mut self, first: u32, most: u32) -> Result<&mut [u8], DiskError> {
        let part = self.select(first, most)?;
        self.disk.change(part)
    }

    /// Writes the changes to the host.
    pub fn flush(&mut self) -> Result<(), DiskError> {
        self.disk.flush()
    }

    /// Reads the group that contains a block, and returns the position of the data in the group.
    ///
    /// - `first`: the number of the first block.
    /// - `most`: the largest number of blocks.
    fn select(&mut self, first: u32, most: u32) -> Result<Range<usize>, DiskError> {
        if first >= self.blocks {
            return Err(DiskError::NoTrack);
        }
        let (group, place) = (first / self.group_blocks, first % self.group_blocks);
        self.disk.select(group / GROUPS_IN_CYLINDER, group % GROUPS_IN_CYLINDER)?;
        let count = most.min(self.group_blocks - place).min(self.blocks - first) as usize;
        let start = HOME_LENGTH + place as usize * BLOCK_LENGTH;
        Ok(start..start + count * BLOCK_LENGTH)
    }
}
