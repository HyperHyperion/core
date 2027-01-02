// SPDX-License-Identifier: QPL-1.0

//! The functions that use a complete disk image: describe it, examine it and copy it.
//!
//! An [`Image`] can have tracks or blocks, and each format. Thus a program does not need to know
//! the kind of the disk before it opens the file.

use std::io;
use std::path::{Path, PathBuf};

use hh_text::CodePage;

use super::block::{BlockDisk, Part};
use super::create::{Contents, Format, write_blocks, write_tracks};
use super::header::{BLOCK_LENGTH, Medium, VolumeHeader, has_header, random_serial};
use super::model::DiskType;
use super::track::{END_OF_TRACK, home_address, records, used_length};
use super::{Access, Compression, Geometry, SerialNumber, TrackStore, invalid, open};

/// Shows how much of the work is complete. The parameters are the completed number of tracks or
/// blocks, and the total number.
pub type Progress<'a> = &'a mut dyn FnMut(u32, u32);

/// The size of a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// The disk has tracks.
    Tracks(Geometry),
    /// The disk has this number of blocks.
    Blocks(u32),
}

/// The parts of a disk.
enum Store {
    Tracks { disk: Box<dyn TrackStore>, device_type: u16 },
    Blocks(BlockDisk),
}

/// A disk image that a program only reads.
pub struct Image {
    store: Store,
    is_large: bool,
}

impl Image {
    /// Opens a disk image.
    ///
    /// - `path`: the name of the file. If the disk has more than one file, this is the first one.
    /// - `shadows`: the name of the shadow files with the changes, if the disk has them.
    pub fn open(path: &Path, shadows: Option<&Path>) -> io::Result<Self> {
        // With this type of access, the disk does not make a new shadow file.
        let access = Access::PretendsToWrite;
        if !has_header(path)? {
            // Such a file contains only the blocks. Thus only its size can show an error.
            let size = path.metadata()?.len();
            if !size.is_multiple_of(BLOCK_LENGTH as u64) {
                return Err(invalid("the file is not a disk image"));
            }
            let disk = BlockDisk::open(path, shadows, access, Part::default())?;
            return Ok(Self { store: Store::Blocks(disk), is_large: false });
        }
        let header = VolumeHeader::read(path)?;
        let store = match header.medium {
            Medium::Tracks => {
                let disk = open(path, shadows, access)?;
                let device_type = full_type(header.device_type);
                Store::Tracks { disk, device_type }
            }
            Medium::Blocks => {
                Store::Blocks(BlockDisk::open(path, shadows, access, Part::default())?)
            }
        };
        Ok(Self { store, is_large: header.is_large })
    }

    /// Returns the size of the disk.
    pub fn size(&self) -> Size {
        match &self.store {
            Store::Tracks { disk, .. } => Size::Tracks(disk.geometry()),
            Store::Blocks(disk) => Size::Blocks(disk.blocks()),
        }
    }

    /// Returns the type and the model. It is `None` if the disk has blocks, because the type of
    /// such a disk is in the configuration of the machine.
    pub fn disk_type(&self) -> Option<DiskType> {
        match &self.store {
            Store::Tracks { disk, device_type } => {
                DiskType::with_cylinders(*device_type, disk.geometry().cylinders)
            }
            Store::Blocks(_) => None,
        }
    }

    /// Returns the serial number of the disk. A disk with blocks has none.
    pub fn serial(&self) -> Option<SerialNumber> {
        match &self.store {
            Store::Tracks { disk, .. } => Some(disk.serial()),
            Store::Blocks(_) => None,
        }
    }

    /// Returns the format.
    pub fn format(&self) -> Format {
        Format { is_large: self.is_large, compression: self.compression() }
    }

    /// Returns the compression method, if the image has the compressed format.
    fn compression(&self) -> Option<Compression> {
        match &self.store {
            Store::Tracks { disk, .. } => disk.compression(),
            Store::Blocks(disk) => disk.compression(),
        }
    }

    /// Returns the number of files that contain the disk, with the shadow files.
    pub fn file_count(&self) -> usize {
        match &self.store {
            Store::Tracks { disk, .. } => disk.file_count(),
            Store::Blocks(disk) => disk.file_count(),
        }
    }

    /// Returns the name of the volume, if the disk has a label.
    ///
    /// - `page`: the character sets of the host and of the guest.
    pub fn volume(&mut self, page: &CodePage) -> io::Result<Option<String>> {
        /// The number of the record with the label, and of the block with the label.
        const RECORD: u8 = 3;
        const BLOCK: u32 = 1;
        let mut buffer = self.buffer();
        let label = match self.size() {
            Size::Tracks(_) => {
                self.read(0, &mut buffer)?;
                records(&buffer).find(|record| record.count.record == RECORD).map(|r| r.data)
            }
            Size::Blocks(_) => {
                let block = &mut buffer[..BLOCK_LENGTH];
                self.read(BLOCK, block)?;
                Some(&*block)
            }
        };
        let Some(mut label) = label.and_then(|label| label.first_chunk::<10>()).copied() else {
            return Ok(None);
        };
        page.decode(&mut label);
        // The label of a Linux disk can have a different name.
        let (name, volume) = label.split_at(4);
        let is_label = [b"VOL1", b"LNX1", b"CMS1"].iter().any(|known| name == *known);
        Ok(is_label.then(|| String::from_utf8_lossy(volume).trim_end().to_owned()))
    }

    /// Reads the complete disk, and returns a text for each error.
    ///
    /// - `progress`: shows how much of the work is complete.
    pub fn check(&mut self, progress: Progress<'_>) -> Vec<String> {
        let mut buffer = self.buffer();
        let (count, step) = self.count();
        let mut errors = Vec::new();
        for first in (0..count).step_by(step as usize) {
            let length = (count - first).min(step);
            let bytes = length as usize * buffer.len() / step as usize;
            if let Err(error) = self.read(first, &mut buffer[..bytes]) {
                errors.push(error.to_string());
            }
            progress(first + length, count);
        }
        errors
    }

    /// Makes a new image with the same contents. The new image contains the changes of the shadow
    /// files. A file that exists is an error. The function returns the names of the files.
    ///
    /// - `path`: the name of the new file. If the disk needs more than one file, the names get a
    ///   number.
    /// - `format`: the format of the new image.
    /// - `progress`: shows how much of the work is complete.
    pub fn copy(
        &mut self,
        path: &Path,
        format: Format,
        progress: Progress<'_>,
    ) -> io::Result<Vec<PathBuf>> {
        /// The type in the header of a disk with blocks. The machine does not use it.
        const USUAL_TYPE: u16 = 0x3370;
        let (size, serial) = (self.size(), self.serial().unwrap_or_else(random_serial));
        let (count, step) = self.count();
        let device_type = match &self.store {
            Store::Tracks { device_type, .. } => *device_type,
            Store::Blocks(_) => USUAL_TYPE,
        };
        let mut read = |first: u32, buffer: &mut [u8]| {
            self.read(first, buffer)?;
            let length = if step == 1 { 1 } else { buffer.len() / BLOCK_LENGTH };
            progress(first + length as u32, count);
            Ok(())
        };
        let contents = Contents { used: count, read: &mut read };
        match size {
            Size::Tracks(geometry) => {
                write_tracks(path, geometry, device_type as u8, format, serial, contents)
            }
            Size::Blocks(blocks) => {
                write_blocks(path, blocks, device_type as u8, format, contents)?;
                Ok(vec![path.to_owned()])
            }
        }
    }

    /// Returns the number of tracks or blocks, and how many of them the buffer contains.
    fn count(&self) -> (u32, u32) {
        /// The number of blocks to read together.
        const STEP: u32 = 120;
        match self.size() {
            Size::Tracks(geometry) => (geometry.cylinders * geometry.heads, 1),
            Size::Blocks(blocks) => (blocks, STEP),
        }
    }

    /// Makes a buffer for a track, or for the blocks that the program reads together.
    fn buffer(&self) -> Vec<u8> {
        let length = match self.size() {
            Size::Tracks(geometry) => geometry.track_size,
            Size::Blocks(_) => self.count().1 as usize * BLOCK_LENGTH,
        };
        vec![0; length]
    }

    /// Reads a track or blocks, and examines them. The text of an error contains the position.
    ///
    /// - `first`: the number of the track or of the first block.
    /// - `buffer`: the buffer. It has the length of a track or of one or more blocks.
    pub fn read(&mut self, first: u32, buffer: &mut [u8]) -> io::Result<()> {
        match &mut self.store {
            Store::Tracks { disk, .. } => {
                let heads = disk.geometry().heads;
                let (cylinder, head) = (first / heads, first % heads);
                let result = disk.read(first, buffer).and_then(|()| {
                    if !buffer.starts_with(&home_address(cylinder, head)) {
                        return Err(invalid("the home address is not correct"));
                    }
                    if !buffer[..used_length(buffer)].ends_with(&END_OF_TRACK) {
                        return Err(invalid("the track does not have an end"));
                    }
                    Ok(())
                });
                result.map_err(|error| describe(format!("cylinder {cylinder}, head {head}"), error))
            }
            Store::Blocks(disk) => {
                let mut complete = 0;
                while complete < buffer.len() {
                    let rest = &mut buffer[complete..];
                    let block = first + (complete / BLOCK_LENGTH) as u32;
                    let data =
                        disk.read(block, (rest.len() / BLOCK_LENGTH) as u32).map_err(|error| {
                            describe(format!("block {block}"), io::Error::other(error))
                        })?;
                    rest[..data.len()].copy_from_slice(data);
                    complete += data.len();
                }
                Ok(())
            }
        }
    }
}

/// Adds the position to an error.
///
/// - `position`: the position on the disk.
/// - `error`: the error.
fn describe(position: String, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{position}: {error}"))
}

/// Returns the number of a device type.
///
/// - `digits`: the last two digits, which the header contains.
fn full_type(digits: u8) -> u16 {
    super::model::FAMILIES
        .iter()
        .map(|family| family.device_type)
        .find(|device_type| *device_type as u8 == digits)
        .unwrap_or(digits.into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::create::{NewBlockDisk, NewDisk};
    use super::super::tests::TestDirectory;
    use super::*;
    use crate::disk::block::BlockModel;
    use crate::disk::track::TrackBuilder;

    /// The formats of the copies.
    const FORMATS: [Format; 4] = [
        Format { is_large: false, compression: None },
        Format { is_large: true, compression: Some(Compression::None) },
        Format { is_large: false, compression: Some(Compression::Zlib) },
        Format { is_large: true, compression: Some(Compression::Bzip2) },
    ];

    /// Ignores how much of the work is complete.
    fn quiet(_done: u32, _total: u32) {}

    /// Copies a disk to each format and back, and compares the last file with the first one.
    ///
    /// - `directory`: the directory for the files.
    /// - `first`: the disk, which is not compressed.
    fn assert_copies(directory: &TestDirectory, first: &Path) {
        for (number, format) in FORMATS.into_iter().enumerate() {
            let [copy, last] = ["copy", "last"].map(|name| directory.0.join(name));
            let mut image = Image::open(first, None).unwrap();
            let mut done = 0;
            assert_eq!(image.copy(&copy, format, &mut |now, _| done = now).unwrap(), [&*copy]);
            assert_eq!(done, image.count().0);

            let mut other = Image::open(&copy, None).unwrap();
            assert_eq!((other.size(), other.serial()), (image.size(), image.serial()));
            let has_header = matches!(image.size(), Size::Tracks(_)) || number != 0;
            assert_eq!(other.format(), if has_header { format } else { Format::default() });
            assert_eq!(other.volume(<&CodePage>::default()).unwrap().as_deref(), Some("TEST01"));
            assert!(other.check(&mut quiet).is_empty());
            other.copy(&last, Format::default(), &mut quiet).unwrap();
            assert!(fs::read(first).unwrap() == fs::read(&last).unwrap(), "{format:?}");
            drop(other);
            [copy, last].iter().for_each(|name| fs::remove_file(name).unwrap());
        }
    }

    #[test]
    fn a_disk_with_tracks_keeps_its_contents() {
        let directory = TestDirectory::new("copy-tracks");
        let path = directory.disk();
        let mut disk = open(&path, None, Access::ReadWrite).unwrap();
        let size = disk.geometry().track_size;
        for head in 1..10 {
            let mut track = TrackBuilder::new(1, head);
            track.record(b"key", &vec![head as u8; 300 * usize::from(head)]);
            disk.write(10 + u32::from(head), &track.finish(size), 0..size).unwrap();
        }
        drop(disk);
        assert_eq!(Image::open(&path, None).unwrap().disk_type().unwrap().name(), "2311-1");
        assert_copies(&directory, &path);
    }

    #[test]
    fn a_disk_with_blocks_keeps_its_contents() {
        let directory = TestDirectory::new("copy-blocks");
        let path = directory.0.join("disk.fba");
        let model = BlockModel::named("3370").unwrap();
        NewBlockDisk { blocks: 1001, ..NewBlockDisk::new(model, "test01") }.create(&path).unwrap();
        let mut disk = BlockDisk::open(&path, None, Access::ReadWrite, Part::default()).unwrap();
        for block in [0, 119, 120, 500, 1000] {
            disk.change(block, 1).unwrap().fill(block as u8 | 1);
        }
        drop(disk);
        assert!(Image::open(&path, None).unwrap().disk_type().is_none());
        assert_copies(&directory, &path);
    }

    #[test]
    fn a_copy_contains_the_changes_of_the_shadow_files() {
        let directory = TestDirectory::new("copy-shadow");
        let (path, copy) = (directory.0.join("disk"), directory.0.join("copy"));
        let shadow = directory.0.join("disk_1.sha");
        let disk_type = DiskType::named("2311").unwrap();
        let format = FORMATS[2];
        NewDisk { format, ..NewDisk::new(disk_type, "first") }.create(&path).unwrap();
        let mut disk = open(&path, Some(&shadow), Access::ReadOnly).unwrap();
        let size = disk.geometry().track_size;
        disk.write(0, &TrackBuilder::new(0, 0).finish(size), 0..size).unwrap();
        drop(disk);

        let names = directory.0.join("none_1.sha");
        assert_eq!(Image::open(&path, Some(&names)).unwrap().file_count(), 1);
        assert!(!names.exists(), "the function only reads");
        let mut image = Image::open(&path, Some(&shadow)).unwrap();
        image.copy(&copy, Format::default(), &mut quiet).unwrap();
        let volume =
            |path: &Path| Image::open(path, None).unwrap().volume(<&CodePage>::default()).unwrap();
        assert_eq!((volume(&path).as_deref(), volume(&copy)), (Some("FIRST"), None));
    }

    #[test]
    fn a_damaged_disk_has_no_copy() {
        let directory = TestDirectory::new("copy-damage");
        let (path, copy) = (directory.disk(), directory.0.join("copy"));
        let mut bytes = fs::read(&path).unwrap();
        bytes[512 + 4096 + 4] = 9;
        // The end of the last track.
        bytes[512 + 19 * 4096 + 21..][..8].fill(0x7F);
        fs::write(&path, bytes).unwrap();
        let mut image = Image::open(&path, None).unwrap();
        let errors = image.check(&mut quiet);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("cylinder 0, head 1: "), "{}", errors[0]);
        assert!(errors[1].starts_with("cylinder 1, head 9: "), "{}", errors[1]);
        for format in FORMATS {
            assert!(image.copy(&copy, format, &mut quiet).is_err());
            assert!(!copy.exists(), "the file is not complete");
        }
        fs::write(&copy, b"old").unwrap();
        for format in FORMATS {
            assert!(image.copy(&copy, format, &mut quiet).is_err());
            assert_eq!(fs::read(&copy).unwrap(), b"old");
        }
        assert!(Image::open(&copy, None).is_err());
    }
}
