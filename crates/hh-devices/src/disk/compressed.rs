// SPDX-License-Identifier: QPL-1.0
// CCKDDASD.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// CCKDDASD64.C (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// Translated to Rust from cckddasd.c and cckddasd64.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A disk image with compressed tracks.
//!
//! The file contains only the used part of each track, and no data for an empty track. A disk can
//! also have shadow files. Each shadow file contains the tracks that changed after the file
//! before it was complete. Only the last file changes.
//!
//! A disk that has blocks uses the same format. There, 120 blocks together take the place of a
//! track.

mod layer;
mod layout;
mod method;
mod queue;
mod space;
#[cfg(test)]
mod tests;

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use super::header::{BLOCK_LENGTH, GROUP_BLOCKS, Kind, Medium, SerialNumber, VolumeHeader};
use super::track::{END_OF_TRACK, HOME_LENGTH, TrackBuilder, home_address, used_length};
use super::{Access, Geometry, TrackStore, invalid};
use crate::compression::Compression;
use layer::{Content, Layer};
use layout::{FreeTotals, Place, SecondHeader, TABLE_ENTRIES, option};
use queue::WriteQueue;

/// The largest number of shadow files.
const MOST_SHADOWS: u8 = 8;
/// The formats of empty tracks.
const EMPTY_FORMATS: [u8; 3] = [0, 1, 2];
/// The format of an empty track with only the usual record zero.
const ONLY_RECORD_ZERO: u8 = 1;
/// The format of an empty track of a Linux disk.
const LINUX: u8 = 2;

/// Makes the image of an empty track, to its end.
///
/// - `format`: the format.
/// - `track`: the cylinder and the head.
fn empty_track(format: u8, (cylinder, head): (u32, u32)) -> Vec<u8> {
    let mut track = TrackBuilder::new(cylinder as u16, head as u16);
    match format {
        ONLY_RECORD_ZERO => {}
        LINUX => (0..12).for_each(|_| _ = track.record(&[], &[0; 4096])),
        // The end of a file is a record without data.
        _ => _ = track.record(&[], &[]),
    }
    track.end()
}

/// The functions that depend on the parts of a disk. The image of a group of blocks has the
/// position of a home address: after a byte for the compression, there is the number of the group.
/// Then the blocks follow.
impl Medium {
    /// Makes the image of an empty track or of blocks with zeros.
    ///
    /// - `format`: the format of an empty track.
    /// - `address`: the cylinder and the head.
    fn empty_image(self, format: u8, address: (u32, u32)) -> Vec<u8> {
        match self {
            Self::Tracks => empty_track(format, address),
            Self::Blocks => {
                let mut image = home_address(address.0, address.1).to_vec();
                image.resize(HOME_LENGTH + GROUP_BLOCKS as usize * BLOCK_LENGTH, 0);
                image
            }
        }
    }

    /// Returns the part of an image that the file contains.
    ///
    /// - `image`: the complete image.
    fn used(self, image: &[u8]) -> io::Result<&[u8]> {
        match self {
            Self::Tracks => Some(&image[..used_length(image)])
                .filter(|used| used.ends_with(&END_OF_TRACK))
                .ok_or_else(|| invalid("the track does not have an end")),
            Self::Blocks => Ok(image),
        }
    }
}

/// The data of a track from the files.
enum Stored {
    /// The track is empty. The number is its format.
    Empty(u8),
    /// The bytes in the file.
    Bytes(Vec<u8>),
}

/// The parts that the control unit and the thread that writes use together.
struct Shared {
    /// The files. The last one contains the newest data.
    layers: Mutex<Vec<Layer>>,
    queue: WriteQueue,
    medium: Medium,
    heads: u32,
    method: Compression,
    level: i16,
    /// The format of an empty track, if the file does not contain it.
    empty_format: u8,
}

impl Shared {
    /// Locks the files.
    fn layers(&self) -> MutexGuard<'_, Vec<Layer>> {
        self.layers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the cylinder and the head of a track.
    ///
    /// - `track`: the number of the track.
    fn address(&self, track: u32) -> (u32, u32) {
        (track / self.heads, track % self.heads)
    }

    /// Returns the true format of an empty track. Some old programs always wrote format zero.
    ///
    /// - `format`: the format in the file.
    fn true_format(&self, format: u16) -> u8 {
        match u8::try_from(format) {
            Ok(0) if self.empty_format == LINUX => LINUX,
            Ok(format) if EMPTY_FORMATS.contains(&format) => format,
            _ => self.empty_format,
        }
    }

    /// Reads a track from the newest file that contains it.
    ///
    /// - `track`: the number of the track.
    fn load(&self, track: u32) -> io::Result<Stored> {
        for layer in self.layers().iter_mut().rev() {
            let entry = layer.entry(track)?;
            match entry.place {
                Place::Below => {}
                Place::Empty => return Ok(Stored::Empty(self.true_format(entry.length))),
                Place::At(position) => {
                    return layer.read(position, entry.length).map(Stored::Bytes);
                }
            }
        }
        Ok(Stored::Empty(self.empty_format))
    }

    /// Compresses a track, and writes it to the last file.
    ///
    /// - `track`: the number of the track.
    /// - `image`: the image of the track, to its end.
    fn store(&self, track: u32, image: &[u8]) -> io::Result<()> {
        let address = self.address(track);
        let empty = EMPTY_FORMATS.into_iter().find(|format| {
            self.true_format((*format).into()) == *format
                && image == self.medium.empty_image(*format, address)
        });
        // The files are not locked during the compression. Thus the program can read tracks.
        let small = match empty {
            Some(_) => Vec::new(),
            None => method::compress(self.method, image, self.level),
        };
        let content = empty.map_or(Content::Bytes(&small), Content::Empty);
        let mut layers = self.layers();
        layers.last_mut().expect("a disk has a file").write(track, content)
    }
}

/// A disk image with compressed tracks.
pub(super) struct CompressedImage {
    shared: Arc<Shared>,
    /// The thread that compresses and writes. It starts with the first change.
    writer: Option<JoinHandle<()>>,
    geometry: Geometry,
    /// The number of cylinders or of blocks.
    size: u32,
    serial: SerialNumber,
}

impl CompressedImage {
    /// Opens a disk.
    ///
    /// - `path`: the name of the first file.
    /// - `volume`: the header of the first file.
    /// - `shadows`: the name of the shadow files, if the disk can have them.
    /// - `access`: what the program can do with the first file.
    pub(super) fn open(
        path: &Path,
        volume: &VolumeHeader,
        shadows: Option<&Path>,
        access: Access,
    ) -> io::Result<Self> {
        let names: Vec<PathBuf> = shadows
            .into_iter()
            .flat_map(|name| (1..=MOST_SHADOWS).map(|sequence| shadow_path(name, sequence)))
            .take_while(|name| name.exists())
            .collect();
        let describe = |name: &Path, error: io::Error| {
            io::Error::new(error.kind(), format!("{}: {error}", name.display()))
        };
        // The program cannot change a file if a different file is after it.
        let permits_first = access == Access::ReadWrite;
        let permits_shadow = permits_first || (access == Access::ReadOnly && shadows.is_some());
        let first = Self::open_last(permits_first && names.is_empty(), |is_writable| {
            Layer::open(path, volume, is_writable)
        });
        let mut layers = vec![first?];
        for (position, name) in names.iter().enumerate() {
            let is_last = position + 1 == names.len();
            let layer = Self::open_last(permits_shadow && is_last, |is_writable| {
                Self::open_shadow(name, volume, &layers[0], is_writable)
            });
            layers.push(layer.map_err(|error| describe(name, error))?);
        }
        let last = layers.last().expect("a disk has a file");
        if permits_shadow && !last.is_writable() {
            let shadows = shadows.ok_or(io::ErrorKind::PermissionDenied)?;
            if names.len() == usize::from(MOST_SHADOWS) {
                return Err(invalid(format!("a disk has {MOST_SHADOWS} shadow files or less")));
            }
            let name = shadow_path(shadows, names.len() as u8 + 1);
            let layer = Self::create_shadow(&name, volume, last);
            layers.push(layer.map_err(|error| describe(&name, error))?);
        }
        Self::with_layers(volume, layers)
    }

    /// Opens a file. If the host does not permit changes, the function opens it again to read it
    /// only.
    ///
    /// - `is_writable`: the program can change the file.
    /// - `open`: opens the file. Its parameter tells if the program can change the file.
    fn open_last(is_writable: bool, open: impl Fn(bool) -> io::Result<Layer>) -> io::Result<Layer> {
        use io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
        match open(is_writable) {
            Err(error)
                if is_writable && matches!(error.kind(), PermissionDenied | ReadOnlyFilesystem) =>
            {
                open(false)
            }
            result => result,
        }
    }

    /// Opens a shadow file.
    ///
    /// - `path`: the name of the file.
    /// - `volume`: the header of the first file.
    /// - `first`: the first file.
    /// - `is_writable`: the program can change the file.
    fn open_shadow(
        path: &Path,
        volume: &VolumeHeader,
        first: &Layer,
        is_writable: bool,
    ) -> io::Result<Layer> {
        let header = VolumeHeader::read(path)?;
        let layer = Layer::open(path, &header, is_writable)?;
        let dimensions = |header: &VolumeHeader| {
            (header.medium, header.heads, header.track_size, header.is_large)
        };
        if header.kind != Kind::Shadow
            || dimensions(&header) != dimensions(volume)
            || layer.header.cylinders != first.header.cylinders
        {
            return Err(invalid("this is not a shadow file of the disk"));
        }
        Ok(layer)
    }

    /// Makes a shadow file without a track.
    ///
    /// - `path`: the name of the file.
    /// - `volume`: the header of the first file.
    /// - `last`: the file before this one.
    fn create_shadow(path: &Path, volume: &VolumeHeader, last: &Layer) -> io::Result<Layer> {
        let volume = VolumeHeader { kind: Kind::Shadow, ..volume.clone() };
        Layer::create(path, &volume, last.header.clone(), Place::Below)
    }

    /// Makes a new disk without a track.
    ///
    /// - `path`: the name of the file. A file that exists is an error.
    /// - `volume`: the header.
    /// - `size`: the number of cylinders or of blocks.
    /// - `method`: the compression method.
    pub(super) fn create(
        path: &Path,
        volume: &VolumeHeader,
        size: u32,
        method: Compression,
    ) -> io::Result<Self> {
        /// The compression method uses its usual level.
        const USUAL_LEVEL: i16 = -1;
        let is_big_endian = cfg!(target_endian = "big");
        let images = volume.images(size).ok_or_else(|| invalid("the disk is too large"))?;
        let header = SecondHeader {
            options: if is_big_endian { option::BIG_ENDIAN } else { 0 },
            tables: images.div_ceil(TABLE_ENTRIES as u32),
            cylinders: size,
            size: 0,
            used: 0,
            free: FreeTotals::default(),
            empty_format: match volume.medium {
                Medium::Tracks => ONLY_RECORD_ZERO,
                Medium::Blocks => 0,
            },
            method: method.code(),
            level: USUAL_LEVEL,
        };
        let layer = Layer::create(path, volume, header, Place::Empty)?;
        Self::with_layers(volume, vec![layer])
    }

    /// Makes the disk from its files.
    ///
    /// - `volume`: the header of the first file.
    /// - `layers`: the files.
    fn with_layers(volume: &VolumeHeader, layers: Vec<Layer>) -> io::Result<Self> {
        let header = &layers.last().expect("a disk has a file").header;
        let method = Compression::from_code(header.method)
            .ok_or_else(|| invalid("the disk image uses an unknown compression method"))?;
        let (geometry, size) = (volume.geometry(header.cylinders), header.cylinders);
        let shared = Shared {
            queue: WriteQueue::default(),
            medium: volume.medium,
            heads: geometry.heads,
            method,
            level: header.level,
            empty_format: if header.empty_format > LINUX { 0 } else { header.empty_format },
            layers: Mutex::new(layers),
        };
        let serial = volume.serial_or_random();
        Ok(Self { shared: Arc::new(shared), writer: None, geometry, size, serial })
    }

    /// Returns the number of cylinders, or the number of blocks if the disk has no tracks.
    pub(super) fn size(&self) -> u32 {
        self.size
    }

    /// Writes all tracks, and completes the last file.
    pub(super) fn close(&mut self) -> io::Result<()> {
        let result = match self.writer.take() {
            Some(writer) => {
                let result = self.shared.queue.close();
                // A panic of the thread is an error of the program, not of the file.
                let _ = writer.join();
                result
            }
            None => Ok(()),
        };
        let mut layers = self.shared.layers();
        result.and(layers.last_mut().map_or(Ok(()), Layer::complete))
    }
}

impl TrackStore for CompressedImage {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn serial(&self) -> SerialNumber {
        self.serial
    }

    fn file_count(&self) -> usize {
        self.shared.layers().len()
    }

    fn compression(&self) -> Option<Compression> {
        Some(self.shared.method)
    }

    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()> {
        let mut copy = |bytes: &[u8]| {
            let (start, rest) = image
                .split_at_mut_checked(bytes.len())
                .ok_or_else(|| invalid("the track is too long"))?;
            start.copy_from_slice(bytes);
            rest.fill(0);
            Ok(())
        };
        if let Some(waiting) = self.shared.queue.find(track) {
            return copy(&waiting);
        }
        match self.shared.load(track)? {
            Stored::Empty(format) => {
                copy(&self.shared.medium.empty_image(format, self.shared.address(track)))
            }
            Stored::Bytes(bytes) => method::expand(&bytes, image),
        }
    }

    fn write(&mut self, track: u32, image: &[u8], _changed: Range<usize>) -> io::Result<()> {
        let image = self.shared.medium.used(image)?;
        if self.writer.is_none() {
            let shared = Arc::clone(&self.shared);
            let run = move || shared.queue.run(|track, image| shared.store(track, image));
            self.writer = Some(thread::Builder::new().name("disk writer".into()).spawn(run)?);
        }
        self.shared.queue.push(track, image.to_vec())
    }
}

impl Drop for CompressedImage {
    fn drop(&mut self) {
        // Nobody can get the error at this time. The header of the file then shows that the
        // changes are not complete.
        let _ = self.close();
    }
}

/// Returns the name of a shadow file. The character before the last dot, or the last character of
/// a name without a dot, is the position of the file.
///
/// - `path`: the name from the configuration.
/// - `sequence`: the position, from 1.
fn shadow_path(path: &Path, sequence: u8) -> PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let (stem, extension) = name.split_at(name.rfind('.').unwrap_or(name.len()));
    let mut changed = stem.to_owned();
    changed.pop();
    path.with_file_name(format!("{changed}{sequence}{extension}"))
}
