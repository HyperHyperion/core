// SPDX-License-Identifier: QPL-1.0
// DASDUTIL.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdutil.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Makes new disk images.

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use hh_host::file::write_at;
use hh_text::CodePage;

use super::block::BlockModel;
use super::compressed::CompressedImage;
use super::header::{Kind, Medium, VolumeHeader, random_serial};
use super::model::DiskType;
use super::plain::{MOST_FILES, segment_character};
use super::track::{COUNT_LENGTH, HOME_LENGTH, TrackBuilder};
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
    /// Permits a file that is larger than 2 GB, or than 4 GB if it is compressed. If this is
    /// false, a large disk that is not compressed has more than one file.
    pub is_large: bool,
    /// The compression method. If it is `None`, the image does not have the compressed format.
    pub compression: Option<Compression>,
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
            is_large: false,
            compression: None,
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
        let Geometry { cylinders, heads, track_size } = self.geometry();
        let cylinder_size = u64::from(heads) * track_size as u64;
        let in_file = if self.is_large || self.compression.is_some() {
            cylinders
        } else {
            ((SMALL_FILE + 1 - BLOCK as u64) / cylinder_size) as u32
        };
        let most = MOST_CYLINDERS.min(in_file.saturating_mul(MOST_FILES.into()));
        if !(1..=most).contains(&cylinders) {
            return Err(invalid(format!("the disk must have 1 to {most} cylinders")));
        }
        examine_volume(self.volume)?;
        let serial = random_serial();
        let mut names = Vec::new();
        for (sequence, start) in (1..).zip((0..cylinders).step_by(in_file as usize)) {
            let end = cylinders.min(start + in_file);
            let is_last = end == cylinders;
            let is_only = is_last && sequence == 1;
            let header = VolumeHeader {
                medium: Medium::Tracks,
                kind: if self.compression.is_some() { Kind::Compressed } else { Kind::Plain },
                is_large: self.is_large,
                heads,
                track_size: track_size as u32,
                device_type: self.disk_type.family.device_type as u8,
                sequence: if is_only { 0 } else { sequence },
                last_cylinder: if is_last { 0 } else { (end - 1) as u16 },
                serial,
            };
            let name = if is_only { path.to_owned() } else { numbered_path(path, sequence) };
            if let Some(method) = self.compression {
                let mut image = CompressedImage::create(&name, &header, cylinders, method)?;
                // All other tracks are empty.
                image.write(0, &self.track(0, 0, track_size), 0..track_size)?;
                image.close()?;
                return Ok(vec![name]);
            }
            let file = OpenOptions::new().write(true).create_new(true).open(&name)?;
            let mut file = BufWriter::new(file);
            file.write_all(&header.to_bytes())?;
            for cylinder in start..end {
                for head in 0..heads {
                    file.write_all(&self.track(cylinder as u16, head as u16, track_size))?;
                }
            }
            file.flush()?;
            names.push(name);
        }
        Ok(names)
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
    /// Permits a compressed file that is larger than 4 GB.
    pub is_large: bool,
    /// The compression method. If it is `None`, the image contains only the blocks.
    pub compression: Option<Compression>,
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
            is_large: false,
            compression: None,
            page: <&CodePage>::default(),
        }
    }

    /// Makes the file of the disk. A file that exists is an error.
    ///
    /// - `path`: the name of the file.
    pub fn create(&self, path: &Path) -> io::Result<()> {
        if !(FEWEST_BLOCKS..=MOST_BLOCKS).contains(&self.blocks) {
            return Err(invalid(format!(
                "the disk must have {FEWEST_BLOCKS} to {MOST_BLOCKS} blocks"
            )));
        }
        examine_volume(self.volume)?;
        let label = self.volume.map(|volume| self.label(volume));
        let label = label.as_ref().map_or(&[][..], |label| label);
        let Some(method) = self.compression else {
            let file = OpenOptions::new().write(true).create_new(true).open(path)?;
            // The host supplies zeros for the blocks that nobody wrote.
            file.set_len(u64::from(self.blocks) * BLOCK as u64)?;
            return write_at(&file, label, BLOCK as u64);
        };
        let header = VolumeHeader {
            medium: Medium::Blocks,
            kind: Kind::Compressed,
            is_large: self.is_large,
            heads: self.blocks,
            track_size: BLOCK as u32,
            device_type: self.model.device_type as u8,
            sequence: 0,
            last_cylinder: 0,
            serial: random_serial(),
        };
        let mut image = CompressedImage::create(path, &header, self.blocks, method)?;
        let mut group = vec![0; image.geometry().track_size];
        group[HOME_LENGTH + BLOCK..][..label.len()].copy_from_slice(label);
        let size = group.len();
        image.write(0, &group, 0..size)?;
        image.close()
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
