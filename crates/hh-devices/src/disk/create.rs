// SPDX-License-Identifier: QPL-1.0
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdutil.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Makes new disk images.

use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use hh_host::file::write_at;
use hh_text::CodePage;

use super::block::BlockModel;
use super::compressed::CompressedImage;
use super::header::{GROUP_BLOCKS, Kind, Medium, SerialNumber, VolumeHeader, random_serial};
use super::model::DiskType;
use super::plain::{MOST_FILES, segment_character};
use super::track::{COUNT_LENGTH, HOME_LENGTH, TrackBuilder, home_address};
use super::{Geometry, TrackStore, invalid};
use crate::compression::Compression;

/// The largest number of bytes in a file, if the files must be smaller than 2 GB.
const SMALL_FILE: u64 = 0x7FFF_FFFF;
/// The host reads and writes blocks of this size.
const BLOCK: usize = 512;
/// The number of bytes in the data of the usual record zero.
const RECORD_ZERO: usize = 8;
/// The largest number of cylinders.
const MOST_CYLINDERS: u32 = 0x1_0000;
/// The smallest number of blocks.
const FEWEST_BLOCKS: u32 = 64;
/// The largest number of blocks.
const MOST_BLOCKS: u32 = i32::MAX as u32;

/// The program that the processor loads from a disk without an operating system: a program
/// status word that stops the processor, and a channel command that does nothing.
const NO_SYSTEM: [u8; 24] = {
    let mut record = [0; 24];
    record[1] = 0x0A;
    record[7] = 0x0F;
    record[8] = 0x03;
    record[15] = 0x01;
    record
};
/// The number of bytes in the second record of the initial program.
const SECOND_RECORD: usize = 144;
/// The owner in the volume label.
const OWNER: &str = "HYPERHYPERION";

/// The format of a new disk image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Format {
    /// Permits a file that is larger than 2 GB, or than 4 GB if it is compressed. If this is
    /// false, a large disk with tracks that is not compressed has more than one file.
    pub is_large: bool,
    /// The compression method. If it is `None`, the image does not have the compressed format.
    pub compression: Option<Compression>,
}

/// The contents of a new disk image.
pub(super) struct Contents<'a> {
    /// The number of tracks or blocks at the start of the disk that the function must read. All
    /// after them are empty, and a compressed image needs no data for them.
    pub(super) used: u32,
    /// Reads a track, or some blocks. The parameters are the number of the track or of the first
    /// block, and the buffer.
    pub(super) read: &'a mut dyn FnMut(u32, &mut [u8]) -> io::Result<()>,
}

/// The files that a function made. If the function does not complete, this value removes them.
#[derive(Default)]
pub struct NewFiles(Vec<PathBuf>);

impl From<Vec<PathBuf>> for NewFiles {
    fn from(names: Vec<PathBuf>) -> Self {
        Self(names)
    }
}

impl NewFiles {
    /// Keeps the files, and returns their names.
    pub fn keep(mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0)
    }
}

impl Drop for NewFiles {
    fn drop(&mut self) {
        for name in &self.0 {
            // The caller gets the first error. An error here has no effect on the result.
            let _ = fs::remove_file(name);
        }
    }
}

/// Makes the files of a disk with tracks, and returns their names. A file that exists is an
/// error.
///
/// - `path`: the name of the file. If the disk needs more than one file, the names get a number.
/// - `geometry`: the dimensions of the disk.
/// - `device_type`: the last two digits of the device type.
/// - `format`: the format of the image.
/// - `serial`: the serial number.
/// - `contents`: the tracks.
pub(super) fn write_tracks(
    path: &Path,
    geometry: Geometry,
    device_type: u8,
    format: Format,
    serial: SerialNumber,
    contents: Contents<'_>,
) -> io::Result<Vec<PathBuf>> {
    let Geometry { cylinders, heads, track_size } = geometry;
    let cylinder_size = u64::from(heads) * track_size as u64;
    let in_file = if format.is_large || format.compression.is_some() {
        cylinders
    } else {
        ((SMALL_FILE + 1 - BLOCK as u64) / cylinder_size) as u32
    };
    let most = MOST_CYLINDERS.min(in_file.saturating_mul(MOST_FILES.into()));
    if !(1..=most).contains(&cylinders) {
        return Err(invalid(format!("the disk must have 1 to {most} cylinders")));
    }
    let mut files = NewFiles::default();
    let mut image = vec![0; track_size];
    for (sequence, start) in (1..).zip((0..cylinders).step_by(in_file as usize)) {
        let end = cylinders.min(start + in_file);
        let is_last = end == cylinders;
        let is_only = is_last && sequence == 1;
        let header = VolumeHeader {
            medium: Medium::Tracks,
            kind: if format.compression.is_some() { Kind::Compressed } else { Kind::Plain },
            is_large: format.is_large,
            heads,
            track_size: track_size as u32,
            device_type,
            sequence: if is_only { 0 } else { sequence },
            last_cylinder: if is_last { 0 } else { (end - 1) as u16 },
            serial,
        };
        let name = if is_only { path.to_owned() } else { numbered_path(path, sequence) };
        if let Some(method) = format.compression {
            let mut disk = CompressedImage::create(&name, &header, cylinders, method)?;
            files.0.push(name);
            for track in 0..contents.used {
                (contents.read)(track, &mut image)?;
                disk.write(track, &image, 0..track_size)?;
            }
            disk.close()?;
            break;
        }
        let file = OpenOptions::new().write(true).create_new(true).open(&name)?;
        files.0.push(name);
        let mut file = BufWriter::new(file);
        file.write_all(&header.to_bytes())?;
        for track in start * heads..end * heads {
            (contents.read)(track, &mut image)?;
            file.write_all(&image)?;
        }
        file.flush()?;
    }
    Ok(files.keep())
}

/// Makes the file of a disk with blocks. A file that exists is an error.
///
/// - `path`: the name of the file.
/// - `blocks`: the number of blocks.
/// - `device_type`: the last two digits of the device type.
/// - `format`: the format of the image.
/// - `contents`: the blocks.
pub(super) fn write_blocks(
    path: &Path,
    blocks: u32,
    device_type: u8,
    format: Format,
    contents: Contents<'_>,
) -> io::Result<()> {
    if !(FEWEST_BLOCKS..=MOST_BLOCKS).contains(&blocks) {
        return Err(invalid(format!("the disk must have {FEWEST_BLOCKS} to {MOST_BLOCKS} blocks")));
    }
    let mut files = NewFiles::default();
    // Each group of blocks has a home address before it, as in the compressed format.
    let mut image = vec![0; HOME_LENGTH + GROUP_BLOCKS as usize * BLOCK];
    let groups = contents.used.div_ceil(GROUP_BLOCKS);
    // Reads a group. It returns the number of bytes in the blocks, because the last group can be
    // shorter.
    let mut read = |group: u32, data: &mut [u8]| {
        let first = group * GROUP_BLOCKS;
        let (data, rest) = data.split_at_mut((blocks - first).min(GROUP_BLOCKS) as usize * BLOCK);
        rest.fill(0);
        (contents.read)(first, data).map(|()| data.len())
    };
    let Some(method) = format.compression else {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        files.0.push(path.to_owned());
        // The host supplies zeros for the blocks that this function does not write.
        file.set_len(u64::from(blocks) * BLOCK as u64)?;
        for group in 0..groups {
            let length = read(group, &mut image[HOME_LENGTH..])?;
            let data = &image[HOME_LENGTH..][..length];
            if data.iter().any(|byte| *byte != 0) {
                write_at(&file, data, u64::from(group * GROUP_BLOCKS) * BLOCK as u64)?;
            }
        }
        files.keep();
        return Ok(());
    };
    let header = VolumeHeader {
        medium: Medium::Blocks,
        kind: Kind::Compressed,
        is_large: format.is_large,
        heads: blocks,
        track_size: BLOCK as u32,
        device_type,
        sequence: 0,
        last_cylinder: 0,
        serial: random_serial(),
    };
    let mut disk = CompressedImage::create(path, &header, blocks, method)?;
    files.0.push(path.to_owned());
    for group in 0..groups {
        let (home, data) = image.split_at_mut(HOME_LENGTH);
        home.copy_from_slice(&home_address(group >> 16, group & 0xFFFF));
        read(group, data)?;
        disk.write(group, &image, 0..image.len())?;
    }
    disk.close()?;
    files.keep();
    Ok(())
}

/// A new disk.
#[derive(Clone, Debug)]
pub struct NewDisk<'a> {
    /// The type and the model.
    pub disk_type: DiskType,
    /// The number of cylinders.
    pub cylinders: u32,
    /// The name of the volume, which has six characters or less. If it is `None`, the disk has
    /// no label and no initial program.
    pub volume: Option<&'a str>,
    /// The format of the image.
    pub format: Format,
    /// The character sets of the host and of the guest.
    pub page: &'static CodePage,
}

impl<'a> NewDisk<'a> {
    /// Makes the description of a disk that has the usual size.
    ///
    /// - `disk_type`: the type and the model.
    /// - `volume`: the name of the volume.
    pub fn new(disk_type: DiskType, volume: &'a str) -> Self {
        Self {
            disk_type,
            cylinders: disk_type.model.cylinders.into(),
            volume: Some(volume),
            format: Format::default(),
            page: <&CodePage>::default(),
        }
    }

    /// Returns the dimensions of the disk.
    pub fn geometry(&self) -> Geometry {
        let family = self.disk_type.family;
        let end = COUNT_LENGTH;
        let track_size = HOME_LENGTH
            + (COUNT_LENGTH + RECORD_ZERO)
            + (COUNT_LENGTH + usize::from(family.longest_record))
            + end;
        Geometry {
            cylinders: self.cylinders,
            heads: family.heads.into(),
            track_size: track_size.next_multiple_of(BLOCK),
        }
    }

    /// Makes the files of the disk, and returns their names. A file that exists is an error.
    ///
    /// - `path`: the name of the file. If the disk needs more than one file, the names get a
    ///   number.
    pub fn create(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        examine_volume(self.volume)?;
        let geometry = self.geometry();
        let mut read = |track: u32, image: &mut [u8]| {
            let (cylinder, head) = (track / geometry.heads, track % geometry.heads);
            image.copy_from_slice(&self.track(cylinder as u16, head as u16, image.len()));
            Ok(())
        };
        let device_type = self.disk_type.family.device_type as u8;
        // Only the first track is not empty.
        let contents = Contents { used: 1, read: &mut read };
        write_tracks(path, geometry, device_type, self.format, random_serial(), contents)
    }

    /// Makes the image of a track. The first track has the initial program and the label. All
    /// other tracks are empty.
    ///
    /// - `cylinder`: the cylinder.
    /// - `head`: the head.
    /// - `size`: the number of bytes in the image.
    fn track(&self, cylinder: u16, head: u16, size: usize) -> Vec<u8> {
        let mut track = TrackBuilder::new(cylinder, head);
        if let (0, 0, Some(volume)) = (cylinder, head, self.volume) {
            track
                .record(&guest::<4>(self.page, "IPL1"), &NO_SYSTEM)
                .record(&guest::<4>(self.page, "IPL2"), &[0; SECOND_RECORD])
                .record(&guest::<4>(self.page, "VOL1"), &self.label(volume));
        }
        track.finish(size)
    }

    /// Makes the volume label.
    ///
    /// - `volume`: the name of the volume.
    fn label(&self, volume: &str) -> [u8; 80] {
        /// The security byte, and the address of the table of contents: cylinder 0, head 1,
        /// record 1.
        const SECURITY_AND_CONTENTS: [u8; 6] = [0xC0, 0, 0, 0, 1, 1];
        volume_label(self.page, volume, SECURITY_AND_CONTENTS)
    }
}

/// A new disk that has blocks, and not tracks.
#[derive(Clone, Debug)]
pub struct NewBlockDisk<'a> {
    /// The model.
    pub model: &'static BlockModel,
    /// The number of blocks.
    pub blocks: u32,
    /// The name of the volume, which has six characters or less. If it is `None`, the disk has
    /// no label.
    pub volume: Option<&'a str>,
    /// The format of the image.
    pub format: Format,
    /// The character sets of the host and of the guest.
    pub page: &'static CodePage,
}

impl<'a> NewBlockDisk<'a> {
    /// Makes the description of a disk that has the usual size.
    ///
    /// - `model`: the model.
    /// - `volume`: the name of the volume.
    pub fn new(model: &'static BlockModel, volume: &'a str) -> Self {
        Self {
            model,
            blocks: model.blocks,
            volume: Some(volume),
            format: Format::default(),
            page: <&CodePage>::default(),
        }
    }

    /// Makes the file of the disk. A file that exists is an error.
    ///
    /// - `path`: the name of the file.
    pub fn create(&self, path: &Path) -> io::Result<()> {
        examine_volume(self.volume)?;
        let label = self.volume.map(|volume| self.label(volume));
        let mut read = |_, blocks: &mut [u8]| {
            blocks.fill(0);
            if let Some(label) = &label {
                blocks[BLOCK..][..label.len()].copy_from_slice(label);
            }
            Ok(())
        };
        // Only the label is not empty.
        let contents = Contents { used: 2, read: &mut read };
        write_blocks(path, self.blocks, self.model.device_type as u8, self.format, contents)
    }

    /// Makes the volume label, which is in the second block.
    ///
    /// - `volume`: the name of the volume.
    fn label(&self, volume: &str) -> [u8; 80] {
        /// The security byte, and the block of the table of contents.
        const SECURITY_AND_CONTENTS: [u8; 6] = [0xC0, 0, 0, 0, 0, 2];
        /// The table of contents: the number of bytes in a part, the number of blocks in a part,
        /// and the number of entries in a part.
        const PARTS: [u8; 12] = [0, 0, 4, 0, 0, 0, 0, 2, 0, 0, 0, 7];
        let mut label = volume_label(self.page, volume, SECURITY_AND_CONTENTS);
        label[21..33].copy_from_slice(&PARTS);
        label
    }
}

/// Examines the name of a volume.
///
/// - `volume`: the name.
fn examine_volume(volume: Option<&str>) -> io::Result<()> {
    if volume.is_some_and(|name| name.chars().count() > 6) {
        return Err(invalid("the name of the volume has more than six characters"));
    }
    Ok(())
}

/// Makes a volume label.
///
/// - `page`: the character sets of the host and of the guest.
/// - `volume`: the name of the volume.
/// - `security_and_contents`: the security byte, and the address of the table of contents.
fn volume_label(page: &CodePage, volume: &str, security_and_contents: [u8; 6]) -> [u8; 80] {
    let mut label = guest(page, "");
    label[..4].copy_from_slice(&guest::<4>(page, "VOL1"));
    label[4..10].copy_from_slice(&guest::<6>(page, &volume.to_uppercase()));
    label[10..16].copy_from_slice(&security_and_contents);
    label[37..51].copy_from_slice(&guest::<14>(page, OWNER));
    label
}

/// Converts a text to the character set of the guest, and adds blanks at the end.
///
/// - `page`: the character sets of the host and of the guest.
/// - `text`: the text.
fn guest<const N: usize>(page: &CodePage, text: &str) -> [u8; N] {
    let mut field = [b' '; N];
    field.iter_mut().zip(text.bytes()).for_each(|(to, from)| *to = from);
    page.encode(&mut field);
    field
}

/// Returns the name of one of the files of a disk. The function adds the position of the file
/// before the first dot of the name, unless the name already has a place for it, such as
/// `disk_1.ckd`.
///
/// - `path`: the name from the caller.
/// - `sequence`: the position, from 1.
fn numbered_path(path: &Path, sequence: u8) -> PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let (stem, extension) = name.split_at(name.find('.').unwrap_or(name.len()));
    let has_place = stem.chars().rev().nth(1) == Some('_');
    let stem = if has_place { &stem[..=stem.rfind('_').unwrap_or(0)] } else { stem };
    let separator = if has_place { "" } else { "_" };
    path.with_file_name(format!("{stem}{separator}{}{extension}", segment_character(sequence)))
}
