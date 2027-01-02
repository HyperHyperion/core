// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The disks.
//!
//! [`open`] finds the format of a disk image and returns a [`TrackStore`], which reads and writes
//! complete tracks. A [`Disk`] adds the functions that do not depend on the format: it keeps the
//! tracks that the program used last, and it does not permit a program to change a disk that the
//! operator protects.
//!
//! The type [`Disk`] is for the disks that have tracks with records of different lengths. The
//! module [`block`] is for the disks that have blocks of the same length.

pub mod block;
mod cache;
mod compressed;
pub mod create;
mod header;
pub mod image;
pub mod model;
mod plain;
pub mod shared;
pub mod track;

use std::fmt;
use std::io;
use std::ops::Range;
use std::path::Path;

pub use crate::compression::Compression;
use cache::TrackCache;
use compressed::CompressedImage;
use header::{Kind, Medium, VolumeHeader};
pub use header::{SERIAL_LENGTH, SerialNumber};

/// The dimensions of a disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// The number of cylinders, which includes the alternate cylinders.
    pub cylinders: u32,
    /// The number of tracks in a cylinder.
    pub heads: u32,
    /// The number of bytes in the image of a track.
    pub track_size: usize,
}

impl Geometry {
    /// Returns the number of a track from the start of the disk. It is `None` if the disk does
    /// not have the track.
    ///
    /// - `cylinder`: the cylinder.
    /// - `head`: the head.
    fn track(&self, cylinder: u32, head: u32) -> Option<u32> {
        (cylinder < self.cylinders && head < self.heads).then(|| cylinder * self.heads + head)
    }
}

/// The place where the host keeps the tracks of a disk. Each format of a disk image implements
/// this trait.
pub trait TrackStore: Send {
    /// Returns the dimensions of the disk.
    fn geometry(&self) -> Geometry;

    /// Returns the serial number of the disk.
    fn serial(&self) -> SerialNumber;

    /// Returns the number of files that contain the disk.
    fn file_count(&self) -> usize;

    /// Returns the compression method. It is `None` if the image does not have the compressed
    /// format.
    fn compression(&self) -> Option<Compression> {
        None
    }

    /// Reads a track.
    ///
    /// - `track`: the number of the track from the start of the disk.
    /// - `image`: the buffer for the track. Its length is the size of a track.
    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()>;

    /// Writes a track.
    ///
    /// - `track`: the number of the track from the start of the disk.
    /// - `image`: the complete image of the track.
    /// - `changed`: the bytes that are different from the bytes in the file.
    fn write(&mut self, track: u32, image: &[u8], changed: Range<usize>) -> io::Result<()>;

    /// Waits until the host has all tracks, and completes the files. The end of the value does
    /// the same, but cannot report an error.
    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Gets the disk for a channel program. If a different system uses the same disk, this
    /// function waits for it. The result tells which tracks other systems changed.
    fn begin(&mut self) -> io::Result<Changes> {
        Ok(Changes::default())
    }

    /// Gives the disk to other systems after a channel program.
    fn end(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Keeps the disk after the channel program.
    fn reserve(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Ends the function of [`TrackStore::reserve`].
    fn release(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The tracks that other systems changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changes {
    /// The numbers of the tracks from the start of the disk.
    Tracks(Vec<u32>),
    /// All tracks can be different.
    All,
}

impl Default for Changes {
    fn default() -> Self {
        Self::Tracks(Vec::new())
    }
}

impl Changes {
    /// The largest number of tracks in the list. With more changes, the list has no advantage.
    const MOST: usize = 16;

    /// Adds changes.
    ///
    /// - `other`: the changes.
    fn add(&mut self, other: &Self) {
        let (Self::Tracks(tracks), Self::Tracks(new)) = (&mut *self, other) else {
            *self = Self::All;
            return;
        };
        for track in new {
            if !tracks.contains(track) {
                tracks.push(*track);
            }
        }
        if tracks.len() > Self::MOST {
            *self = Self::All;
        }
    }

    /// Returns true if a track is possibly different.
    ///
    /// - `track`: the number of the track.
    fn contains(&self, track: u32) -> bool {
        match self {
            Self::Tracks(tracks) => tracks.contains(&track),
            Self::All => true,
        }
    }
}

/// What a program can do with a disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// The program can read and write.
    #[default]
    ReadWrite,
    /// The program gets an error when it writes.
    ReadOnly,
    /// The program does not get an error when it writes, but the disk does not change.
    PretendsToWrite,
}

impl Access {
    /// Returns what the program can do if the disk can have shadow files. The changes go to a
    /// shadow file. Thus the program can write, but the first file stays as it is.
    ///
    /// - `has_shadows`: the disk can have shadow files.
    pub fn with_shadows(self, has_shadows: bool) -> Self {
        if self == Self::ReadOnly && has_shadows { Self::ReadWrite } else { self }
    }
}

/// The reason why a disk did not do a function.
#[derive(Debug)]
pub enum DiskError {
    /// The disk does not have the track or the block.
    NoTrack,
    /// The image of the track is not correct, or the track is too short for the data.
    InvalidTrack,
    /// The operator does not permit the program to write.
    ReadOnly,
    /// The host reported an error.
    Host(io::Error),
}

impl fmt::Display for DiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTrack => f.write_str("the disk does not have this position"),
            Self::InvalidTrack => f.write_str("the format of the track is not correct"),
            Self::ReadOnly => f.write_str("the disk is read-only"),
            Self::Host(error) => write!(f, "the host reported an error: {error}"),
        }
    }
}

impl std::error::Error for DiskError {}

/// Opens a disk image. The start of the file shows its format.
///
/// - `path`: the name of the file. If the disk has more than one file, this is the first one.
/// - `shadows`: the name of the shadow files, which get the changes of a compressed disk. One
///   character of the name is the position of the file.
/// - `access`: what the program can do with the file. If this is [`Access::ReadOnly`] and the disk
///   has shadow files, the program can write, but only to a shadow file.
pub fn open(
    path: &Path,
    shadows: Option<&Path>,
    access: Access,
) -> io::Result<Box<dyn TrackStore>> {
    let header = VolumeHeader::read(path)?;
    if header.medium != Medium::Tracks {
        return Err(invalid("the disk has blocks, and not tracks"));
    }
    match (header.kind, shadows) {
        (Kind::Compressed, _) => {
            Ok(Box::new(CompressedImage::open(path, &header, shadows, access)?))
        }
        (Kind::Plain, None) => Ok(Box::new(plain::PlainImage::open(path, header, access)?)),
        (Kind::Plain, Some(_)) => {
            Err(invalid("only a compressed disk image can have shadow files"))
        }
        (Kind::Shadow, _) => Err(invalid("the file contains only the changes of a disk image")),
    }
}

/// Makes the error for a disk image that is not correct.
///
/// - `reason`: the reason.
fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// A disk. It has one current track, which the program reads and changes.
pub struct Disk {
    store: Box<dyn TrackStore>,
    access: Access,
    geometry: Geometry,
    cache: TrackCache,
    /// The position of the current track in the cache.
    current: Option<usize>,
    /// The bytes of the current track that the file does not have yet.
    changed: Range<usize>,
    /// Takes the data of a program that only pretends to write.
    discarded: Vec<u8>,
}

impl Disk {
    /// Makes a disk.
    ///
    /// - `store`: the disk image.
    /// - `access`: what the program can do with the disk.
    pub fn new(store: Box<dyn TrackStore>, access: Access) -> Self {
        let geometry = store.geometry();
        Self {
            store,
            access,
            geometry,
            cache: TrackCache::default(),
            current: None,
            changed: 0..0,
            discarded: Vec::new(),
        }
    }

    /// Returns the dimensions of the disk.
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Returns what the program can do with the disk.
    pub fn access(&self) -> Access {
        self.access
    }

    /// Returns the disk image.
    pub fn store(&self) -> &dyn TrackStore {
        &*self.store
    }

    /// Makes a track the current one. Before that, this function writes the changes of the track
    /// that was current.
    ///
    /// - `cylinder`: the cylinder.
    /// - `head`: the head.
    pub fn select(&mut self, cylinder: u32, head: u32) -> Result<(), DiskError> {
        let number = self.geometry.track(cylinder, head).ok_or(DiskError::NoTrack)?;
        if self.current.is_some_and(|current| self.cache.number(current) == number) {
            return Ok(());
        }
        self.flush()?;
        self.current = self.cache.find(number);
        if self.current.is_none() {
            let (place, image) = self.cache.replace(number, self.geometry.track_size);
            let result = self.store.read(number, image).map_err(DiskError::Host);
            let is_valid = image.starts_with(&track::home_address(cylinder, head));
            if let Err(error) = result.and(is_valid.then_some(()).ok_or(DiskError::InvalidTrack)) {
                self.cache.remove(place);
                return Err(error);
            }
            self.current = Some(place);
        }
        Ok(())
    }

    /// Returns the image of the current track. It is empty if no track is current.
    pub fn track(&self) -> &[u8] {
        self.current.map_or(&[], |current| self.cache.image(current))
    }

    /// Returns a part of the current track, to change it.
    ///
    /// - `part`: the position of the bytes in the image.
    pub fn change(&mut self, part: Range<usize>) -> Result<&mut [u8], DiskError> {
        let Some(current) = self.current else { return Err(DiskError::NoTrack) };
        if part.end > self.geometry.track_size {
            return Err(DiskError::InvalidTrack);
        }
        match self.access {
            Access::ReadOnly => Err(DiskError::ReadOnly),
            Access::PretendsToWrite => {
                self.discarded.resize(part.len(), 0);
                Ok(&mut self.discarded)
            }
            Access::ReadWrite => {
                self.changed = if self.changed.is_empty() {
                    part.clone()
                } else {
                    self.changed.start.min(part.start)..self.changed.end.max(part.end)
                };
                Ok(&mut self.cache.image_mut(current)[part])
            }
        }
    }

    /// Writes the changes of the current track to the host.
    pub fn flush(&mut self) -> Result<(), DiskError> {
        let changed = std::mem::take(&mut self.changed);
        let Some(current) = self.current.filter(|_| !changed.is_empty()) else { return Ok(()) };
        let (number, image) = (self.cache.number(current), self.cache.image(current));
        self.store.write(number, image, changed).map_err(|error| {
            // The cache must not contain data that the file does not have.
            self.cache.remove(current);
            self.current = None;
            DiskError::Host(error)
        })
    }

    /// Gets the disk for a channel program. If a different system uses the same disk, this
    /// function waits for it. The result tells which tracks other systems changed.
    pub fn begin(&mut self) -> Result<Changes, DiskError> {
        let result = self.store.begin();
        self.forget(result.as_ref().unwrap_or(&Changes::All));
        result.map_err(DiskError::Host)
    }

    /// Writes the changes to the host, and gives the disk to other systems.
    pub fn end(&mut self) -> Result<(), DiskError> {
        let result = self.flush();
        result.and(self.store.end().map_err(DiskError::Host))
    }

    /// Keeps the disk for this system after the channel program.
    pub fn reserve(&mut self) -> Result<(), DiskError> {
        self.store.reserve().map_err(DiskError::Host)
    }

    /// Ends the function of [`Disk::reserve`].
    pub fn release(&mut self) -> Result<(), DiskError> {
        self.store.release().map_err(DiskError::Host)
    }

    /// Removes tracks from the cache.
    ///
    /// - `changes`: the tracks.
    fn forget(&mut self, changes: &Changes) {
        self.cache.forget(|number| changes.contains(number));
        if self.current.is_some_and(|current| !self.cache.has_track(current)) {
            (self.current, self.changed) = (None, 0..0);
        }
    }

    /// Writes the last changes, and completes the files. The end of the value does the same, but
    /// cannot report an error.
    pub fn close(mut self) -> Result<(), DiskError> {
        self.flush()?;
        self.store.close().map_err(DiskError::Host)
    }
}

impl Drop for Disk {
    /// Writes the last changes.
    fn drop(&mut self) {
        // Nobody can get the error at this time. A control unit calls `flush` after each
        // channel program, and reports the error.
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests;
