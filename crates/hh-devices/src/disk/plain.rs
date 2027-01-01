// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A disk image that is not compressed. All tracks have the same size in the file.
//!
//! A large disk can have more than one file. The last character of the file name, before the
//! first dot, is then the position of the file: `1` to `9`, and then `A` to `R`.

use std::fs::{File, OpenOptions};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use hh_host::file::{read_at, write_at};

use super::header::{HEADER_LENGTH, Kind, VolumeHeader};
use super::{Access, Geometry, SerialNumber, TrackStore, invalid};

/// The largest number of files of one disk.
pub(super) const MOST_FILES: u8 = 27;

/// One file of a disk.
struct Segment {
    file: File,
    /// The number of the track after the last track in this file.
    end: u32,
}

/// A disk image that is not compressed.
pub(super) struct PlainImage {
    segments: Vec<Segment>,
    geometry: Geometry,
    serial: SerialNumber,
}

impl PlainImage {
    /// Opens all files of a disk.
    ///
    /// - `path`: the name of the first file.
    /// - `first`: the header of the first file.
    /// - `access`: what the program can do with the disk.
    pub(super) fn open(path: &Path, first: VolumeHeader, access: Access) -> io::Result<Self> {
        let (heads, track_size) = (first.heads, first.track_size);
        let serial = first.serial_or_random();
        let mut segments = Vec::new();
        let mut cylinders = 0;
        let mut header = first;
        for sequence in 1..=MOST_FILES {
            let name = if sequence == 1 { path.to_owned() } else { segment_path(path, sequence) };
            let describe = |error: io::Error| {
                io::Error::new(error.kind(), format!("{}: {error}", name.display()))
            };
            if sequence != 1 {
                header = VolumeHeader::read(&name).map_err(describe)?;
            }
            if (header.heads, header.track_size) != (heads, track_size) {
                return Err(describe(invalid("the tracks are different from the first file")));
            }
            let is_writable = access == Access::ReadWrite;
            let file =
                OpenOptions::new().read(true).write(is_writable).open(&name).map_err(describe)?;
            let size = file.metadata().map_err(describe)?.len();
            let (count, is_last) = examine(&header, size, sequence, cylinders).map_err(describe)?;
            cylinders += count;
            segments.push(Segment { file, end: cylinders * heads });
            if is_last {
                let geometry = Geometry { cylinders, heads, track_size: track_size as usize };
                return Ok(Self { segments, geometry, serial });
            }
        }
        Err(invalid(format!("the disk has more than {MOST_FILES} files")))
    }

    /// Returns the file that contains a track, and the position of the track in the file.
    ///
    /// - `track`: the number of the track from the start of the disk.
    fn locate(&self, track: u32) -> io::Result<(&File, u64)> {
        let mut start = 0;
        for segment in &self.segments {
            if track < segment.end {
                let offset = u64::from(track - start) * self.geometry.track_size as u64;
                return Ok((&segment.file, HEADER_LENGTH as u64 + offset));
            }
            start = segment.end;
        }
        Err(invalid("the disk does not have this track"))
    }
}

/// Examines if the header of a file agrees with the size of the file. It returns the number of
/// cylinders in the file, and if this is the last file.
///
/// - `header`: the header.
/// - `size`: the number of bytes in the file.
/// - `sequence`: the position of the file in the disk, from 1.
/// - `first_cylinder`: the number of cylinders in the files before this one.
fn examine(
    header: &VolumeHeader,
    size: u64,
    sequence: u8,
    first_cylinder: u32,
) -> io::Result<(u32, bool)> {
    let cylinder_size = u64::from(header.heads) * u64::from(header.track_size);
    let data_size = size.saturating_sub(HEADER_LENGTH as u64);
    let cylinders = u32::try_from(data_size / cylinder_size).unwrap_or(u32::MAX);
    let is_complete = data_size.is_multiple_of(cylinder_size);
    if header.kind != Kind::Plain || cylinders == 0 || !is_complete || cylinders > 0x1_0000 {
        return Err(invalid("the size of the file does not agree with its header"));
    }
    let last_cylinder = u32::from(header.last_cylinder);
    // Some programs put the number of cylinders into the header of a disk that has one file.
    let is_only = sequence == 1 && last_cylinder == cylinders;
    if !is_only && header.sequence != sequence && (header.sequence, sequence) != (0, 1) {
        return Err(invalid("the file is not in the correct sequence"));
    }
    let is_last = is_only || last_cylinder == 0;
    if !is_last && last_cylinder != first_cylinder + cylinders - 1 {
        return Err(invalid("the last cylinder in the header is not correct"));
    }
    Ok((cylinders, is_last))
}

/// Returns the character that shows the position of a file in the disk.
///
/// - `sequence`: the position, from 1.
pub(super) fn segment_character(sequence: u8) -> char {
    char::from(if sequence <= 9 { b'0' + sequence } else { b'A' + sequence - 10 })
}

/// Returns the name of a file that is not the first one.
///
/// - `path`: the name of the first file.
/// - `sequence`: the position, from 1.
pub(super) fn segment_path(path: &Path, sequence: u8) -> PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let (stem, extension) = name.split_at(name.find('.').unwrap_or(name.len()));
    let mut changed = stem.to_owned();
    changed.pop();
    changed.push(segment_character(sequence));
    changed.push_str(extension);
    path.with_file_name(changed)
}

impl TrackStore for PlainImage {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn serial(&self) -> SerialNumber {
        self.serial
    }

    fn file_count(&self) -> usize {
        self.segments.len()
    }

    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()> {
        let (file, offset) = self.locate(track)?;
        read_at(file, image, offset)
    }

    fn write(&mut self, track: u32, image: &[u8], changed: Range<usize>) -> io::Result<()> {
        let (file, offset) = self.locate(track)?;
        write_at(file, &image[changed.clone()], offset + changed.start as u64)
    }
}
