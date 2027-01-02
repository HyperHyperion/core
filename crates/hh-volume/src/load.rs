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

//! Makes a new disk with data sets.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use hh_devices::disk::create::{Format, NewDisk, NewFiles};
use hh_devices::disk::model::{Capacity, DiskFamily, DiskType};
use hh_devices::disk::track::records;
use hh_devices::disk::{self, Access, TrackStore};
use hh_text::CodePage;

use crate::dataset::{Extent, NAME_LENGTH, NewLabel, address, guest};
use crate::layout::{Attributes, Contents, Layout, NewDataset, Unit, in_line};
use crate::unload::Unload;
use crate::writer::{BlockWriter, End, Placer};
use crate::{Dataset, Date, Organization, Position, RecordKind, directory, half, invalid};

/// The number of bytes in a label of the table of contents, without its key.
const LABEL_LENGTH: usize = 96;
/// The number of bytes in the key and in the data of a block of a directory or of a catalog.
const DIRECTORY_KEY: usize = 8;
const DIRECTORY_DATA: usize = 256;
/// The key of the last block of a directory, and the name after the last entry.
const LAST_KEY: [u8; DIRECTORY_KEY] = [0xFF; DIRECTORY_KEY];
/// The largest number of tracks in a data set with members.
const MOST_TRACKS: u32 = 0xFFFF;

/// The options for a new disk.
#[derive(Clone, Copy, Debug)]
pub struct NewVolume {
    /// The format of the image.
    pub format: Format,
    /// Adds the alternate cylinders, if the description has no number of cylinders.
    pub with_alternates: bool,
    /// The day for the labels of the data sets.
    pub created: Date,
    /// The character sets of the host and of the guest.
    pub page: &'static CodePage,
}

/// Makes a disk with data sets, and returns the names of its files. If there is an error, the
/// function removes the files.
///
/// - `layout`: the description of the disk.
/// - `path`: the name of the new file. A file that exists is an error.
/// - `options`: the other properties of the disk.
pub fn load(layout: &Layout, path: &Path, options: NewVolume) -> io::Result<Vec<PathBuf>> {
    let NewVolume { format, with_alternates, created, page } = options;
    let model = layout.disk_type.model;
    let alternates = if with_alternates { model.alternate_cylinders } else { 0 };
    let usual = u32::from(model.cylinders) + u32::from(alternates);
    let cylinders = layout.cylinders.unwrap_or(usual);
    let program = layout.program.as_deref().map(|path| {
        fs::read(path).and_then(|deck| read_program(&deck)).map_err(|error| describe(path, &error))
    });
    let program = program.transpose()?;
    let new = NewDisk { cylinders, format, page, ..NewDisk::new(layout.disk_type, &layout.volume) };
    // The next lines write to the files. After an error, this value removes them.
    let files = NewFiles::from(new.create(path)?);
    let mut loader = Loader {
        disk: disk::open(path, None, Access::ReadWrite)?,
        family: layout.disk_type.family,
        volume: &layout.volume,
        created,
        page,
        next: 1,
        contents: None,
        labels: Vec::new(),
    };
    if program.is_some() && loader.has_short_tracks() {
        loader.next = 2;
    }
    for dataset in &layout.datasets {
        loader.add(dataset).map_err(|error| in_line(dataset.line, &error))?;
    }
    let contents = loader.write_contents()?;
    loader.write_first_track(program.as_deref(), contents)?;
    loader.disk.close()?;
    Ok(files.keep())
}

/// Adds the name of a file to an error.
///
/// - `path`: the name.
/// - `error`: the error.
fn describe(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// The key and the data of a label in the table of contents.
type Label = ([u8; NAME_LENGTH], [u8; LABEL_LENGTH]);

/// Writes the data sets.
struct Loader<'a> {
    disk: Box<dyn TrackStore>,
    family: &'static DiskFamily,
    /// The name of the volume.
    volume: &'a str,
    created: Date,
    page: &'static CodePage,
    /// The first track that is free.
    next: u32,
    /// The place for the table of contents, if the description has it.
    contents: Option<Extent>,
    /// The labels of the data sets.
    labels: Vec<Label>,
}

/// A data set after its blocks are on the disk.
struct Loaded {
    attributes: Attributes,
    end: End,
    /// The number of bytes in the last block of the directory.
    directory_used: u8,
}

impl Loader<'_> {
    /// Adds a data set.
    ///
    /// - `new`: the description.
    fn add(&mut self, new: &NewDataset) -> io::Result<()> {
        let space = new.space;
        let unit = match space.unit {
            Unit::Cylinder => self.family.heads.into(),
            Unit::Track => 1,
        };
        let first = self.next.next_multiple_of(unit);
        let size = space.primary.saturating_mul(unit);
        if new.contents == Contents::TableOfContents {
            self.contents = Some(Extent { first, tracks: size });
            return self.reserve(first, size);
        }
        let loaded = self.fill(new, first, size).map_err(|error| match new.contents.file() {
            Some(path) => describe(path, &error),
            None => error,
        })?;
        let used = loaded.end.last.track + 1;
        let tracks = size.max(used.next_multiple_of(unit));
        self.reserve(first, tracks)?;
        let Attributes { organization, format, record_length, block_length, key_length } =
            loaded.attributes;
        let dataset = Dataset {
            name: new.name.clone(),
            organization,
            format,
            record_length,
            block_length,
            key_length,
            created: Some(self.created),
            expires: None,
            referenced: None,
            last: Some(loaded.end.last),
            extents: vec![Extent { first, tracks }],
        };
        let label = NewLabel {
            volume: self.volume,
            space,
            directory_used: loaded.directory_used,
            free: loaded.end.free,
        };
        self.labels.push(dataset.to_label(&label, self.family.heads.into(), self.page));
        Ok(())
    }

    /// Keeps tracks for a data set. The next data set starts after them.
    ///
    /// - `first`: the first track.
    /// - `tracks`: the number of tracks.
    fn reserve(&mut self, first: u32, tracks: u32) -> io::Result<()> {
        let geometry = self.disk.geometry();
        self.next = first.saturating_add(tracks);
        if self.next > geometry.cylinders * geometry.heads {
            return Err(invalid("the disk is too small for the data sets"));
        }
        Ok(())
    }

    /// Writes the blocks of a data set.
    ///
    /// - `new`: the description.
    /// - `first`: the first track.
    /// - `size`: the number of tracks from the description.
    fn fill(&mut self, new: &NewDataset, first: u32, size: u32) -> io::Result<Loaded> {
        let attributes = new.attributes;
        match &new.contents {
            Contents::Transmission(path) => {
                self.fill_library(first, Unload::from_transmission(&fs::read(path)?)?)
            }
            Contents::Unload(path) => {
                self.fill_library(first, Unload::from_unload(&fs::read(path)?)?)
            }
            Contents::Records(path) => {
                let file = BufReader::new(File::open(path)?);
                fill_records(self.writer(first, size), file, attributes)
            }
            Contents::ErrorLog => {
                let end = self.fill_error_log(first, size)?;
                Ok(Loaded { attributes, end, directory_used: 0 })
            }
            Contents::Catalog => {
                let end = self.fill_catalog(first, size)?;
                Ok(Loaded { attributes, end, directory_used: 0 })
            }
            Contents::Empty | Contents::TableOfContents => {
                fill_empty(self.writer(first, size), new.space.directory, attributes)
            }
        }
    }

    /// Starts to write blocks.
    ///
    /// - `first`: the first track.
    /// - `most`: the largest number of tracks.
    fn writer(&mut self, first: u32, most: u32) -> BlockWriter<'_> {
        BlockWriter::new(&mut *self.disk, self.family, first, most)
    }

    /// Writes the directory and the members of a partitioned data set. The blocks get new
    /// positions. Thus the function changes the addresses in the directory.
    ///
    /// - `first`: the first track.
    /// - `library`: the data set.
    fn fill_library(&mut self, first: u32, mut library: Unload) -> io::Result<Loaded> {
        let mut placer = Placer::new(self.family);
        let mut moved = Moved { blocks: HashMap::new(), positions: Vec::new() };
        for (number, block) in library.blocks.iter().enumerate() {
            let (key, data) = block.parts();
            moved.positions.push(placer.place(key.len(), data.len())?);
            if let Some(old) = block.old.filter(|_| number > library.directory) {
                moved.blocks.entry(old).or_insert(number);
            }
        }
        moved.change(&mut library)?;
        let mut writer = self.writer(first, MOST_TRACKS);
        for block in &library.blocks {
            let (key, data) = block.parts();
            writer.write(key, data)?;
        }
        let last = library.blocks[..library.directory].last();
        let directory_used = last.map_or(0, |block| half(block.parts().1, 0) as u8);
        Ok(Loaded { attributes: library.attributes, end: writer.finish()?, directory_used })
    }

    /// Writes the start of the error log. The program IFCDIP00 of the operating system makes the
    /// same record.
    ///
    /// - `first`: the first track.
    /// - `size`: the number of tracks.
    fn fill_error_log(&mut self, first: u32, size: u32) -> io::Result<End> {
        const LENGTH: usize = 40;
        let heads = u32::from(self.family.heads);
        let track_length = u32::from(self.family.track_length);
        let space = self.family.record_space(0, LENGTH as u32).usual;
        // The system gives a message when the log uses 90 percent of its space.
        let most_on_track = track_length * 9 / 10;
        let most = (size.saturating_mul(most_on_track) / track_length).max(1);
        let start = address(first, heads);
        let mut record = [0; LENGTH];
        let mut put = |start: usize, bytes: &[u8]| {
            record[start..start + bytes.len()].copy_from_slice(bytes);
        };
        put(0, &[0xFF; 2]);
        put(2, &start);
        put(6, &address((first + size).saturating_sub(1), heads));
        // The address of the next record, and of the last record that a program read.
        for position in [11, 22] {
            put(position + 2, &start);
            put(position + 6, &[1]);
        }
        put(18, &((track_length - space) as u16).to_be_bytes());
        put(20, &(track_length as u16).to_be_bytes());
        put(29, &((heads - 1) as u16).to_be_bytes());
        put(31, &(most_on_track as u16).to_be_bytes());
        put(33, &[0xF0 | self.unit_type().to_be_bytes()[3]]);
        put(34, &address(first + most - 1, heads));
        put(39, &[0xFF]);
        let mut writer = self.writer(first, size);
        writer.write(&[], &record)?;
        writer.finish()
    }

    /// Writes a catalog of OS/360. It has only the data sets that the system needs to start.
    ///
    /// - `first`: the first track.
    /// - `size`: the number of tracks.
    fn fill_catalog(&mut self, first: u32, size: u32) -> io::Result<End> {
        /// The data sets in the index `SYS1`.
        const DATASETS: [&str; 8] =
            ["DUMP", "IMAGELIB", "LINKLIB", "NUCLEUS", "PARMLIB", "PROCLIB", "SAMPLIB", "SYSJOBQE"];
        /// The name of the first entry in each index.
        const CONTROL: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
        /// The value for the last record in the label. It tells the system that the catalog has
        /// its format.
        const IS_READY: u8 = 0xFF;
        let on_track = self.family.records_on_track(DIRECTORY_KEY as u32, DIRECTORY_DATA as u32);
        let count = size.saturating_mul(on_track);
        if count < 2 {
            return Err(invalid("the catalog needs one track or more"));
        }
        // Each entry has a name, the address of a block, the number of half words after it, and
        // these half words.
        let name = |name: &str| guest::<8>(name, self.page);
        let [_, _, track_high, track_low] = (size - 1).to_be_bytes();
        let volume_index = [
            // The last block of this index, the last block of the catalog, and the first block
            // that is free.
            &CONTROL[..],
            &[0, 0, 1, 5, track_high, track_low, on_track as u8, 0, 0, 0, 3, 0, 0, 0],
            &name("SYS1"),
            &[0, 0, 2, 0],
        ]
        .concat();
        let mut index = [&CONTROL[..], &[0, 0, 2, 3, 0, 0, 2, 0, 0, 0]].concat();
        for dataset in DATASETS {
            index.extend(name(dataset));
            index.extend([0, 0, 0, 7, 0, 1]);
            index.extend(self.unit_type().to_be_bytes());
            index.extend(guest::<6>(self.volume, self.page));
            index.extend([0; 2]);
        }
        let mut writer = self.writer(first, size);
        for entries in [volume_index, index] {
            writer.write(&LAST_KEY, &directory_block(&entries))?;
        }
        for _ in 2..count {
            writer.write(&[0; DIRECTORY_KEY], &[0; DIRECTORY_DATA])?;
        }
        let End { last, free } = writer.finish()?;
        Ok(End { last: Position { record: IS_READY, ..last }, free })
    }

    /// Returns the code of the disk type in the operating system.
    fn unit_type(&self) -> u32 {
        match self.family.device_type {
            0x2305 if self.family.track_length == 14568 => 0x3000_2006,
            0x2305 => 0x3000_2007,
            0x2311 => 0x3000_2001,
            0x2314 => 0x30C0_2008,
            0x3330 => 0x3050_2009,
            0x3340 => 0x3050_200A,
            0x3350 => 0x3050_200B,
            0x3375 => 0x3050_200C,
            0x3380 => 0x3050_200E,
            0x3390 => 0x3050_200F,
            0x9345 => 0x3050_2004,
            _ => 0,
        }
    }

    /// Returns true if the first track is too short for the program of the system.
    fn has_short_tracks(&self) -> bool {
        self.family.device_type == 0x2311
    }

    /// Writes the table of contents, and returns the address of its first label. Without a place
    /// in the description, it comes after the last data set.
    fn write_contents(&mut self) -> io::Result<[u8; 5]> {
        let heads = u32::from(self.family.heads);
        let on_track = self.family.records_on_track(NAME_LENGTH as u32, LABEL_LENGTH as u32);
        // The first two labels describe the disk.
        let count = self.labels.len() as u32 + 2;
        let needed = count.div_ceil(on_track);
        let extent = self.contents.unwrap_or(Extent { first: self.next, tracks: needed });
        if extent.tracks < needed {
            return Err(invalid(format!("the table of contents needs {needed} tracks")));
        }
        if self.contents.is_none() {
            self.reserve(extent.first, extent.tracks)?;
        }
        let empty = extent.tracks * on_track - count;
        let mut last = [0; 5];
        last[..4].copy_from_slice(&address(extent.first + needed - 1, heads));
        last[4] = ((count - 1) % on_track + 1) as u8;
        let volume = self.volume_label(extent, last, empty);
        let free_space = free_space_label();
        let labels = std::mem::take(&mut self.labels);
        let mut writer = self.writer(extent.first, extent.tracks);
        for (key, data) in [&volume, &free_space].into_iter().chain(&labels) {
            writer.write(key, data)?;
        }
        for _ in 0..empty {
            writer.write(&[0; NAME_LENGTH], &[0; LABEL_LENGTH])?;
        }
        writer.finish()?;
        let [a, b, c, d] = address(extent.first, heads);
        Ok([a, b, c, d, 1])
    }

    /// Makes the label that describes the table of contents and the disk (format 4).
    ///
    /// - `extent`: the place of the table of contents.
    /// - `last`: the address of the last label of a data set.
    /// - `empty`: the number of empty labels.
    fn volume_label(&self, extent: Extent, last: [u8; 5], empty: u32) -> Label {
        /// The system must calculate the free space when it uses the disk for the first time.
        const NO_FREE_SPACE: u8 = 0x80;
        let (family, geometry) = (self.family, self.disk.geometry());
        let usual = DiskType::with_cylinders(family.device_type, geometry.cylinders)
            .map_or(0, |disk| disk.model.cylinders);
        let gaps = match family.capacity {
            // The overhead of a block with a key, of the last block, the part for the key, the
            // flags, and the tolerance, which is 512 for a disk without one.
            Capacity::Old([key_gap, gap, factor, divisor]) => {
                let both = (key_gap + gap) as u8;
                let has_tolerance = divisor != 0;
                let last = if has_tolerance { key_gap as u8 } else { both };
                let tolerance = if has_tolerance { factor / (divisor / 512) } else { 512 };
                let [high, low] = tolerance.to_be_bytes();
                [both, last, key_gap as u8, 0x01, high, low]
            }
            // The system calculates the capacity with a different formula.
            Capacity::One(_) | Capacity::Two(_) => [0, 0, 0, 0x30, 0, 0],
        };
        let mut data = [0; LABEL_LENGTH];
        let mut put = |start: usize, bytes: &[u8]| {
            data[start..start + bytes.len()].copy_from_slice(bytes);
        };
        put(0, &[0xF4]);
        put(1, &last);
        put(6, &(empty as u16).to_be_bytes());
        put(8, &usual.to_be_bytes());
        put(14, &[NO_FREE_SPACE, 1]);
        put(18, &(geometry.cylinders as u16).to_be_bytes());
        put(20, &family.heads.to_be_bytes());
        put(22, &family.track_length.to_be_bytes());
        put(24, &gaps);
        put(30, &[family.records_on_track(NAME_LENGTH as u32, LABEL_LENGTH as u32) as u8]);
        let blocks = family.records_on_track(DIRECTORY_KEY as u32, DIRECTORY_DATA as u32);
        put(31, &[blocks as u8]);
        let is_at_end = (extent.first + extent.tracks).is_multiple_of(geometry.heads);
        put(61, &extent.to_bytes(geometry.heads, is_at_end));
        ([0x04; NAME_LENGTH], data)
    }

    /// Writes the first track again. It gets the address of the table of contents, and the
    /// program that the processor loads.
    ///
    /// - `program`: the program.
    /// - `contents`: the address of the table of contents.
    fn write_first_track(&mut self, program: Option<&[u8]>, contents: [u8; 5]) -> io::Result<()> {
        /// The first record: a program status word, and two channel commands. They read the
        /// second record, and continue there.
        const START: [u8; 24] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0x06, 0, 0x3A, 0x98, 0x60, 0, 0, 0x60, 0x08, 0, 0x3A, 0x98, 0,
            0, 0, 0,
        ];
        /// The second record: channel commands that find the fourth record and read it to
        /// address 0, and the address of the record.
        const COMMANDS: [u8; 43] = [
            0x07, 0, 0x3A, 0xB8, 0x40, 0, 0, 0x06, 0x31, 0, 0x3A, 0xBE, 0x40, 0, 0, 0x05, 0x08, 0,
            0x3A, 0xA0, 0, 0, 0, 0, 0x06, 0, 0, 0, 0x20, 0, 0x7F, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0x04,
        ];
        /// The end of the second record, if the program is on the second track.
        const ON_SECOND_TRACK: [u8; 11] = [0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1];
        /// The position of the address in the volume label.
        const CONTENTS: usize = 11;
        let mut image = vec![0; self.disk.geometry().track_size];
        self.disk.read(0, &mut image)?;
        let found = records(&image).skip(1);
        let mut first: Vec<_> =
            found.map(|record| (record.key.to_vec(), record.data.to_vec())).collect();
        let [(_, start), (_, commands), (_, label)] = &mut first[..] else {
            return Err(invalid("the first track is not correct"));
        };
        label[CONTENTS..CONTENTS + contents.len()].copy_from_slice(&contents);
        if program.is_some() {
            start.copy_from_slice(&START);
            commands[..COMMANDS.len()].copy_from_slice(&COMMANDS);
            if self.has_short_tracks() {
                commands[32..COMMANDS.len()].copy_from_slice(&ON_SECOND_TRACK);
            }
        }
        let is_short = self.has_short_tracks();
        let mut writer = self.writer(0, 1);
        for (key, data) in &first {
            writer.write(key, data)?;
        }
        let too_long = |_| invalid("the program of the disk is too long for the first track");
        if let Some(program) = program {
            if is_short {
                writer.finish()?;
                writer = self.writer(1, 1);
            }
            writer.write(&[], program).map_err(too_long)?;
        }
        writer.finish()?;
        Ok(())
    }
}

/// The new positions of the blocks in a partitioned data set.
struct Moved {
    /// The number of the block for each old position.
    blocks: HashMap<Position, usize>,
    /// The new position of each block.
    positions: Vec<Position>,
}

impl Moved {
    /// Changes all addresses in a partitioned data set.
    ///
    /// - `library`: the data set.
    fn change(&self, library: &mut Unload) -> io::Result<()> {
        /// The position of the address in an entry of the directory, and its length.
        const START: usize = directory::NAME_LENGTH;
        const USER: usize = directory::ENTRY_LENGTH;
        /// The number of bytes in an address with the number of a list after it.
        const ADDRESS: usize = 4;
        let (directory, members) = library.blocks.split_at_mut(library.directory);
        // A note list is a block with addresses. More than one member can use it.
        let mut note_lists = HashSet::new();
        for block in directory {
            let data = &mut block.bytes[block.key_length..];
            for entry in directory::entries(data)?.0 {
                let entry = &mut data[entry];
                let flags = entry[USER - 1];
                let count = usize::from((flags & directory::USER_ADDRESSES) >> 5);
                self.replace(&mut entry[START..])?;
                let user = &mut entry[USER..];
                if user.len() < count * ADDRESS {
                    return Err(invalid("the directory is not correct"));
                }
                if flags & directory::ALIAS == 0 && count >= 2 && user[7] != 0 {
                    note_lists.insert((self.find(&user[4..])?, usize::from(user[7])));
                }
                for address in user.as_chunks_mut::<ADDRESS>().0.iter_mut().take(count) {
                    self.replace(address)?;
                }
            }
        }
        for (number, count) in note_lists {
            let list = &mut members[number - library.directory];
            let data = &mut list.bytes[list.key_length..];
            let data = data
                .get_mut(..count * ADDRESS)
                .ok_or_else(|| invalid("a list of addresses in a member is too short"))?;
            for address in data.as_chunks_mut::<ADDRESS>().0 {
                self.replace(address)?;
            }
        }
        Ok(())
    }

    /// Finds the block at an old address.
    ///
    /// - `address`: two bytes with the track, and the record.
    fn find(&self, address: &[u8]) -> io::Result<usize> {
        let old = Position { track: half(address, 0).into(), record: address[2] };
        self.blocks.get(&old).copied().ok_or_else(|| {
            let Position { track, record } = old;
            invalid(format!("the block {record} on the track {track} is missing"))
        })
    }

    /// Replaces an old address with the new one. An address that is zero does not change, because
    /// it means that there is no block.
    ///
    /// - `address`: two bytes with the track, and the record.
    fn replace(&self, address: &mut [u8]) -> io::Result<()> {
        if address[..3] != [0; 3] {
            let Position { track, record } = self.positions[self.find(address)?];
            address[..2].copy_from_slice(&(track as u16).to_be_bytes());
            address[2] = record;
        }
        Ok(())
    }
}

/// Writes the records of a file to a sequential data set. All records have the same length.
///
/// - `writer`: writes the blocks.
/// - `file`: the file.
/// - `attributes`: the properties of the records.
fn fill_records(
    mut writer: BlockWriter<'_>,
    mut file: impl Read,
    mut attributes: Attributes,
) -> io::Result<Loaded> {
    let Attributes { organization, format, record_length, block_length, key_length } =
        &mut attributes;
    if !matches!(organization, Organization::Sequential | Organization::Direct) {
        return Err(invalid("the organization must be PS or DA"));
    }
    if format.kind() != RecordKind::Fixed {
        return Err(invalid("the record format must be F or FB"));
    }
    if *block_length == 0 {
        *block_length = *record_length;
    }
    if *record_length == 0 {
        *record_length = *block_length;
    }
    let (record, mut length) = (usize::from(*record_length), usize::from(*block_length));
    if length == 0 || length % record != 0 || (length != record && !format.is_blocked()) {
        return Err(invalid("the length of a block does not agree with that of a record"));
    }
    let key = usize::from(*key_length);
    if key != 0 && (length != record || key >= record) {
        return Err(invalid("only a longer record that is not in a larger block can have a key"));
    }
    let mut block = Vec::with_capacity(length);
    loop {
        block.clear();
        let found = file.by_ref().take(length as u64).read_to_end(&mut block)?;
        if found == 0 {
            break;
        }
        // Zeros complete the last record.
        length = found.next_multiple_of(record);
        block.resize(length, 0);
        let (key, data) = block.split_at(key);
        writer.write(key, data)?;
    }
    writer.write(&[], &[])?;
    Ok(Loaded { attributes, end: writer.finish()?, directory_used: 0 })
}

/// Writes a data set without data. It has the empty directory, if it is partitioned, and the last
/// block of a file.
///
/// - `writer`: writes the blocks.
/// - `blocks`: the number of blocks in the directory.
/// - `attributes`: the properties of the records.
fn fill_empty(
    mut writer: BlockWriter<'_>,
    blocks: u32,
    attributes: Attributes,
) -> io::Result<Loaded> {
    let mut directory_used = 0;
    if attributes.organization == Organization::Partitioned {
        let first = directory_block(&[]);
        directory_used = first[1];
        for number in 0..blocks {
            if number == 0 {
                writer.write(&LAST_KEY, &first)?;
            } else {
                writer.write(&[0; DIRECTORY_KEY], &[0; DIRECTORY_DATA])?;
            }
        }
    }
    writer.write(&[], &[])?;
    Ok(Loaded { attributes, end: writer.finish()?, directory_used })
}

/// Makes the last block of a directory or of an index.
///
/// - `entries`: the entries. The function adds the one that shows the end.
fn directory_block(entries: &[u8]) -> [u8; DIRECTORY_DATA] {
    let end = 2 + entries.len();
    let used = end + directory::ENTRY_LENGTH;
    let mut block = [0; DIRECTORY_DATA];
    block[..2].copy_from_slice(&(used as u16).to_be_bytes());
    block[2..end].copy_from_slice(entries);
    block[end..end + LAST_KEY.len()].copy_from_slice(&LAST_KEY);
    block
}

/// Makes the label for the free space (format 5). It is empty, because the system calculates the
/// free space.
fn free_space_label() -> Label {
    let (mut key, mut data) = ([0; NAME_LENGTH], [0; LABEL_LENGTH]);
    key[..4].fill(0x05);
    data[0] = 0xF5;
    (key, data)
}

/// Reads the program that the processor loads from a disk. The file is an object deck: cards of
/// 80 bytes, which a compiler made.
///
/// - `deck`: the contents of the file.
fn read_program(deck: &[u8]) -> io::Result<Vec<u8>> {
    /// The first byte of each card, and the names `TXT` and `END` in the guest.
    const FIRST: u8 = 0x02;
    const TEXT: [u8; 3] = [0xE3, 0xE7, 0xE3];
    const END: [u8; 3] = [0xC5, 0xD5, 0xC4];
    /// The position and the largest number of the bytes of the program on a card.
    const START: usize = 16;
    const MOST: usize = 56;
    /// The largest program.
    const MOST_BYTES: usize = 0x7FFF;
    let mut program = Vec::new();
    for card in deck.as_chunks::<80>().0 {
        if card[0] != FIRST {
            return Err(invalid("the file is not an object deck"));
        }
        if card[1..4] == END {
            return Ok(program);
        }
        if card[1..4] == TEXT {
            let start = u32::from_be_bytes([0, card[5], card[6], card[7]]) as usize;
            let length = usize::from(half(card, 10));
            let end = start + length;
            if length > MOST || end > MOST_BYTES {
                return Err(invalid("a card of the program is not correct"));
            }
            program.resize(program.len().max(end), 0);
            program[start..end].copy_from_slice(&card[START..START + length]);
        }
    }
    Err(invalid("the last card of the program is missing"))
}
