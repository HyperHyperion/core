// SPDX-License-Identifier: QPL-1.0
// CCKDDASD.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// CCKDDASD64.C (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// Translated to Rust from cckddasd.c and cckddasd64.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! One file of a compressed disk: the first file, or a shadow file with the changes.
//!
//! A new version of a track always goes to a free space. Then the table gets its position. Thus
//! the old version is in the file until the new one is complete, and the tables are correct also
//! if the program ends suddenly.

use std::fs::{File, OpenOptions, TryLockError};
use std::ops::Range;
use std::path::Path;
use std::{io, iter};

use hh_host::file::{read_at, write_at};

use super::super::header::{HEADER_LENGTH, VolumeHeader};
use super::super::invalid;
use super::layout::{
    Entry, FREE_SPACE_MARK, Layout, Place, SECOND_HEADER_LENGTH, SecondHeader, TABLE_ENTRIES,
    option,
};
use super::space::FreeSpace;

/// The position of the first table.
const TABLES_START: u64 = (HEADER_LENGTH + SECOND_HEADER_LENGTH) as u64;
/// The limits for the old versions of tracks that stay in the file, as a number of bytes.
const OLD_VERSIONS: Range<u64> = 0x10_0000..0x100_0000;

/// The new data of a track.
#[derive(Clone, Copy, Debug)]
pub(super) enum Content<'a> {
    /// The track is empty. The number is its format.
    Empty(u8),
    /// The bytes for the file.
    Bytes(&'a [u8]),
}

/// A second table.
type Table = [Entry; TABLE_ENTRIES];

/// The information that is necessary to change a file.
struct Changes {
    space: FreeSpace,
    /// The position and the length of the old versions. Their space becomes free only after the
    /// host wrote the new versions to the disk.
    old: Vec<(u64, u64)>,
    /// The number of bytes in the old versions.
    old_length: u64,
    /// The free bytes that the file reserves for tracks.
    reserved: u64,
    /// The header shows that the changes are not complete.
    is_open: bool,
}

/// One file of a compressed disk.
pub(super) struct Layer {
    file: File,
    layout: Layout,
    pub(super) header: SecondHeader,
    /// The places of the second tables.
    places: Vec<Place>,
    /// The second tables that the program used.
    tables: Vec<Option<Box<Table>>>,
    /// It is `None` if the file is read-only.
    changes: Option<Changes>,
}

impl Layer {
    /// Opens a file.
    ///
    /// - `path`: the name of the file.
    /// - `volume`: the first header of the file.
    /// - `is_writable`: the program can change the file.
    pub(super) fn open(path: &Path, volume: &VolumeHeader, is_writable: bool) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(is_writable).open(path)?;
        lock(&file, is_writable)?;
        let mut bytes = [0; SECOND_HEADER_LENGTH];
        read_at(&file, &mut bytes, HEADER_LENGTH as u64)?;
        let (header, layout) = SecondHeader::from_bytes(volume.is_large, &bytes);
        let tracks = u64::from(header.cylinders) * u64::from(volume.heads);
        let tables = tracks.div_ceil(TABLE_ENTRIES as u64);
        if !(1..=0x1_0000).contains(&header.cylinders) || u64::from(header.tables) < tables {
            return Err(invalid("the second header of the disk image is not correct"));
        }
        let mut bytes = vec![0; tables as usize * layout.position_length()];
        read_at(&file, &mut bytes, TABLES_START)?;
        let bytes = bytes.chunks_exact(layout.position_length());
        let places = bytes.map(|mut bytes| Place::get(layout, &mut bytes)).collect();
        let mut layer = Self::with_places(file, layout, header, places);
        if is_writable {
            layer.changes = Some(layer.examine()?);
        }
        Ok(layer)
    }

    /// Makes a new file. A file that exists is an error.
    ///
    /// - `path`: the name of the file.
    /// - `volume`: the first header.
    /// - `header`: the second header. The function sets the fields for the free space.
    /// - `place`: the place of all tables. This is not a position in the file.
    pub(super) fn create(
        path: &Path,
        volume: &VolumeHeader,
        header: SecondHeader,
        place: Place,
    ) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
        lock(&file, true)?;
        let is_big_endian = header.options & option::BIG_ENDIAN != 0;
        let layout = Layout { is_large: volume.is_large, is_big_endian };
        let places = vec![place; header.tables as usize];
        let mut bytes = volume.to_bytes().to_vec();
        bytes.extend_from_slice(&header.to_bytes(layout));
        places.iter().for_each(|place| place.put(layout, &mut bytes));
        write_at(&file, &bytes, 0)?;
        let mut layer = Self::with_places(file, layout, header, places);
        layer.changes = Some(layer.examine()?);
        // A file without a track is also complete.
        layer.start_changes()?;
        layer.complete()?;
        Ok(layer)
    }

    /// Makes the description of a file that the program cannot change.
    ///
    /// - `file`: the file.
    /// - `layout`: the layout of its numbers.
    /// - `header`: the second header.
    /// - `places`: the places of the second tables.
    fn with_places(file: File, layout: Layout, header: SecondHeader, places: Vec<Place>) -> Self {
        let tables = places.iter().map(|_| None).collect();
        Self { file, layout, header, places, tables, changes: None }
    }

    /// Reads all tables, and finds the free space. The list of free spaces in the file is not
    /// necessary for this, and it is not correct if a program ended suddenly.
    fn examine(&self) -> io::Result<Changes> {
        let first_table = u64::from(self.header.tables) * self.layout.position_length() as u64;
        let mut used: Vec<Range<u64>> = iter::once(0..TABLES_START + first_table).collect();
        let mut reserved = 0;
        for place in &self.places {
            let Place::At(position) = *place else { continue };
            used.push(position..position.saturating_add(self.layout.table_length() as u64));
            for entry in self.read_table(position)?.iter() {
                let Place::At(position) = entry.place else { continue };
                // The size is zero in files from old programs.
                let size = entry.size.max(entry.length);
                used.push(position..position.saturating_add(size.into()));
                reserved += u64::from(size - entry.length);
            }
        }
        let size = self.file.metadata()?.len();
        if used.iter().any(|part| part.end > size) {
            return Err(invalid("a part of the disk image is not in the file"));
        }
        let space = FreeSpace::between(used, self.layout.largest_file())?;
        Ok(Changes { space, old: Vec::new(), old_length: 0, reserved, is_open: false })
    }

    /// Reads a second table from the file.
    ///
    /// - `position`: the position in the file.
    fn read_table(&self, position: u64) -> io::Result<Box<Table>> {
        let mut bytes = vec![0; self.layout.table_length()];
        read_at(&self.file, &mut bytes, position)?;
        let mut table = Box::new([Entry::BELOW; TABLE_ENTRIES]);
        let bytes = bytes.chunks_exact(self.layout.entry_length());
        for (entry, bytes) in table.iter_mut().zip(bytes) {
            *entry = Entry::from_bytes(self.layout, bytes);
        }
        Ok(table)
    }

    /// Returns the entry of a track.
    ///
    /// - `track`: the number of the track.
    pub(super) fn entry(&mut self, track: u32) -> io::Result<Entry> {
        let (index, entry) = (track as usize / TABLE_ENTRIES, track as usize % TABLE_ENTRIES);
        if self.tables[index].is_none() {
            self.tables[index] = Some(match self.places[index] {
                Place::Empty => Box::new([Entry::empty(self.header.empty_format); TABLE_ENTRIES]),
                Place::Below => Box::new([Entry::BELOW; TABLE_ENTRIES]),
                Place::At(position) => self.read_table(position)?,
            });
        }
        Ok(self.tables[index].as_ref().map_or(Entry::BELOW, |table| table[entry]))
    }

    /// Reads the bytes of a track.
    ///
    /// - `position`: the position in the file.
    /// - `length`: the number of bytes.
    pub(super) fn read(&self, position: u64, length: u16) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length.into()];
        read_at(&self.file, &mut bytes, position)?;
        Ok(bytes)
    }

    /// Writes a track.
    ///
    /// - `track`: the number of the track.
    /// - `content`: the new data.
    pub(super) fn write(&mut self, track: u32, content: Content<'_>) -> io::Result<()> {
        let old = self.entry(track)?;
        let new = match content {
            Content::Empty(format) => Entry::empty(format),
            Content::Bytes(bytes) => {
                self.start_changes()?;
                let length = bytes.len() as u64;
                let (position, size) = self.allocate(length, u16::MAX.into())?;
                let result = write_at(&self.file, bytes, position);
                // The sizes are not more than the longest length, which has 16 bits.
                let new =
                    Entry { place: Place::At(position), length: length as u16, size: size as u16 };
                if let Err(error) = result {
                    self.release(new)?;
                    return Err(error);
                }
                new
            }
        };
        if new == old {
            return Ok(());
        }
        self.start_changes()?;
        if let Err(error) = self.set_entry(track, new) {
            self.release(new)?;
            return Err(error);
        }
        self.release(old)
    }

    /// Changes the entry of a track, in the file and in the storage of the program.
    ///
    /// - `track`: the number of the track.
    /// - `new`: the new entry.
    fn set_entry(&mut self, track: u32, new: Entry) -> io::Result<()> {
        let (index, number) = (track as usize / TABLE_ENTRIES, track as usize % TABLE_ENTRIES);
        let mut bytes = Vec::new();
        if let Place::At(position) = self.places[index] {
            new.put(self.layout, &mut bytes);
            let offset = (number * self.layout.entry_length()) as u64;
            write_at(&self.file, &bytes, position + offset)?;
            if let Some(table) = &mut self.tables[index] {
                table[number] = new;
            }
            return Ok(());
        }
        // The file does not have the table. Thus this is the first change of its tracks.
        self.entry(track)?;
        let mut table = self.tables[index].take().expect("the function `entry` reads the table");
        table[number] = new;
        table.iter().for_each(|entry| entry.put(self.layout, &mut bytes));
        let (position, _) = self.allocate(bytes.len() as u64, bytes.len() as u64)?;
        write_at(&self.file, &bytes, position)?;
        bytes.clear();
        let place = Place::At(position);
        place.put(self.layout, &mut bytes);
        let offset = (index * self.layout.position_length()) as u64;
        write_at(&self.file, &bytes, TABLES_START + offset)?;
        (self.places[index], self.tables[index]) = (place, Some(table));
        Ok(())
    }

    /// Returns the information to change the file.
    fn changes(&mut self) -> io::Result<&mut Changes> {
        self.changes.as_mut().ok_or_else(|| io::ErrorKind::ReadOnlyFilesystem.into())
    }

    /// Returns true if the program can change the file.
    pub(super) fn is_writable(&self) -> bool {
        self.changes.is_some()
    }

    /// Finds space in the file. It returns the position and the length.
    ///
    /// - `length`: the necessary number of bytes.
    /// - `longest`: the largest permitted length.
    fn allocate(&mut self, length: u64, longest: u64) -> io::Result<(u64, u64)> {
        let changes = self.changes()?;
        let reserve = |changes: &mut Changes, found: (u64, u64)| {
            changes.reserved += found.1 - length;
            found
        };
        if let Some(found) = changes.space.take(length, longest) {
            return Ok(reserve(changes, found));
        }
        // Without this limit, a program that always writes the same track makes a large file.
        let limit = (changes.space.end() / 8).clamp(OLD_VERSIONS.start, OLD_VERSIONS.end);
        if changes.old_length < limit
            && let Some(position) = changes.space.extend(length)
        {
            return Ok((position, length));
        }
        self.settle()?;
        let changes = self.changes()?;
        if let Some(found) = changes.space.take(length, longest) {
            return Ok(reserve(changes, found));
        }
        let position = changes.space.extend(length).ok_or_else(|| {
            io::Error::new(io::ErrorKind::FileTooLarge, "the disk image has its largest size")
        })?;
        Ok((position, length))
    }

    /// Records that the space of a track is not necessary. It becomes free later.
    ///
    /// - `entry`: the old entry of the track.
    fn release(&mut self, entry: Entry) -> io::Result<()> {
        if let Place::At(position) = entry.place {
            let size = entry.size.max(entry.length);
            let changes = self.changes()?;
            changes.old.push((position, size.into()));
            changes.old_length += u64::from(size);
            changes.reserved -= u64::from(size - entry.length);
        }
        Ok(())
    }

    /// Makes the space of the old versions free. Before this, the host writes the new versions
    /// to the disk.
    fn settle(&mut self) -> io::Result<()> {
        self.file.sync_data()?;
        let changes = self.changes()?;
        for (position, length) in changes.old.drain(..) {
            changes.space.release(position, length);
        }
        changes.old_length = 0;
        Ok(())
    }

    /// Writes the second header.
    fn write_header(&self) -> io::Result<()> {
        write_at(&self.file, &self.header.to_bytes(self.layout), HEADER_LENGTH as u64)
    }

    /// Records in the header that the changes are not complete. A different program then knows
    /// that the list of free spaces is not correct.
    fn start_changes(&mut self) -> io::Result<()> {
        if !self.changes()?.is_open {
            self.header.options |= option::OPEN | option::WRITTEN;
            self.write_header()?;
            self.changes()?.is_open = true;
        }
        Ok(())
    }

    /// Writes the list of free spaces and the header, and makes the file as short as possible.
    pub(super) fn complete(&mut self) -> io::Result<()> {
        if !self.changes.as_ref().is_some_and(|changes| changes.is_open) {
            return Ok(());
        }
        self.settle()?;
        let layout = self.layout;
        let changes = self.changes()?;
        let (space, reserved) = (&changes.space, changes.reserved);
        let mut bytes = Vec::new();
        if space.list().next().is_some() {
            bytes.extend_from_slice(&FREE_SPACE_MARK);
            bytes.resize(layout.entry_length(), 0);
            for number in space.list().flat_map(|(position, length)| [position, length]) {
                layout.put(&mut bytes, number, layout.position_length());
            }
        }
        let place = if bytes.is_empty() { Some(0) } else { space.place_for_list(layout) };
        // If there is no place for the list, the header continues to show that the changes are
        // not complete. The next program then finds the free space again.
        let Some(list) = place else { return Ok(()) };
        let (size, free) = (space.end(), space.totals(list, reserved));
        let end = size.max(list + bytes.len() as u64);
        self.file.set_len(end)?;
        write_at(&self.file, &bytes, list)?;
        self.header.size = size;
        self.header.used = size - free.total;
        self.header.free = free;
        self.header.options &= !option::OPEN;
        self.write_header()?;
        self.file.sync_data()?;
        self.changes()?.is_open = false;
        Ok(())
    }
}

/// Locks a file. Thus two programs cannot change it at the same time.
///
/// - `file`: the file.
/// - `is_writable`: the program can change the file. If this is false, other programs can read it.
fn lock(file: &File, is_writable: bool) -> io::Result<()> {
    let result = if is_writable { file.try_lock() } else { file.try_lock_shared() };
    match result {
        Err(TryLockError::WouldBlock) => {
            Err(io::Error::new(io::ErrorKind::ResourceBusy, "a different program uses the file"))
        }
        // Some file systems do not have locks.
        Ok(()) | Err(TryLockError::Error(_)) => Ok(()),
    }
}
