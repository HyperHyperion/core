// SPDX-License-Identifier: QPL-1.0
// VMFPLC2.C  (C) Copyright Ivan S. Warren 2010-2012
//            (C) Copyright "Fish" (David B. Trout), 2019
// Translated to Rust from vmfplc2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The files of CMS on a tape.
//!
//! Two programs of CMS write such tapes: `VMFPLC2`, and the command `TAPE`. Each block starts with
//! the name of its type. A file has one block with its properties, and blocks with its data.
//! `VMFPLC2` writes the properties first, and `TAPE` writes them last.

mod control;

use std::fmt;
use std::io;
use std::path::Path;

use hh_devices::tape::{Item, TapeImage};
use hh_text::CodePage;

use crate::tape::{Tape, TapeOptions, write_new};
use crate::{RecordKind, half, invalid};

pub(crate) use control::read_line;
pub use control::{Content, Control, Entry, Statement};

/// The number of bytes before the contents of each block.
const TYPE_LENGTH: usize = 5;
/// The number of bytes in the unit of CMS for the space of a file.
const UNIT: usize = 800;
/// The number of bytes in the length before a record of variable length.
const LENGTH_FIELD: usize = 2;
/// The largest number of bytes in a record.
const MAXIMUM_RECORD: usize = 65535;
/// A blank in the character set of the guest.
const BLANK: u8 = 0x40;

/// The program that wrote a tape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CmsFormat {
    /// The program `VMFPLC2`.
    #[default]
    Vmfplc2,
    /// The command `TAPE`. Early versions of CMS can only read this format.
    Tape,
}

/// The positions of the properties in their block, without the type of the block.
struct Fields {
    length: usize,
    name: usize,
    file_type: usize,
    mode: usize,
    /// A copy of the mode.
    second_mode: Option<usize>,
    /// The month, the day, the hour and the minute.
    time: usize,
    year: usize,
    /// The number of the next record that a program writes. The number of the next record that it
    /// reads follows.
    next_record: usize,
    records: usize,
    format: usize,
    flags: usize,
    record_length: usize,
    data_blocks: usize,
    extended: Option<ExtendedFields>,
}

/// The positions of the properties that only `VMFPLC2` uses.
struct ExtendedFields {
    /// The number of units in the last block. The number of full blocks follows.
    last_units: usize,
    /// The number of records with four bytes.
    records: usize,
    /// The time from the year to the second.
    time: usize,
}

/// The bit in the flags for a year after 1999.
const SECOND_CENTURY: u8 = 0x08;

impl CmsFormat {
    /// Returns the type of a block with the properties of a file.
    fn properties_type(self) -> [u8; TYPE_LENGTH] {
        match self {
            Self::Vmfplc2 => [0x02, 0xD7, 0xD3, 0xC3, 0xC8],
            Self::Tape => [0x02, 0xC3, 0xD4, 0xE2, 0xD5],
        }
    }

    /// Returns the type of a block with data.
    fn data_type(self) -> [u8; TYPE_LENGTH] {
        match self {
            Self::Vmfplc2 => [0x02, 0xD7, 0xD3, 0xC3, 0xC4],
            Self::Tape => [0x02, 0xC3, 0xD4, 0xE2, 0x40],
        }
    }

    /// Returns the largest number of bytes in a block with data.
    fn block_length(self) -> usize {
        match self {
            Self::Vmfplc2 => 5 * UNIT,
            Self::Tape => UNIT,
        }
    }

    /// Returns the positions of the properties.
    fn fields(self) -> &'static Fields {
        match self {
            Self::Vmfplc2 => &Fields {
                length: 72,
                name: 0,
                file_type: 8,
                time: 16,
                next_record: 20,
                mode: 24,
                second_mode: None,
                records: 26,
                format: 30,
                flags: 31,
                record_length: 32,
                data_blocks: 36,
                year: 38,
                extended: Some(ExtendedFields { last_units: 40, records: 56, time: 62 }),
            },
            Self::Tape => &Fields {
                length: UNIT,
                next_record: 0,
                second_mode: Some(4),
                records: 6,
                format: 10,
                flags: 11,
                record_length: 12,
                data_blocks: 16,
                year: 18,
                time: 20,
                name: 64,
                file_type: 72,
                mode: 80,
                extended: None,
            },
        }
    }
}

/// The time of the last change of a file, in the time zone of the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CmsTime {
    /// The year.
    pub year: u16,
    /// The month, from 1.
    pub month: u8,
    /// The day, from 1.
    pub day: u8,
    /// The hour.
    pub hour: u8,
    /// The minute.
    pub minute: u8,
    /// The second. Only `VMFPLC2` writes it.
    pub second: u8,
}

impl fmt::Display for CmsTime {
    /// Shows the year first, and the seconds last.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { year, month, day, hour, minute, second } = self;
        write!(f, "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
    }
}

/// The records of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Records {
    /// The records have the same length, or different lengths.
    kind: RecordKind,
    /// The length of each record, or that of the longest one.
    length: usize,
    count: usize,
    /// The records without a space between them. If they have different lengths, the length comes
    /// before each record.
    data: Vec<u8>,
}

impl Records {
    /// Starts a file without records of different lengths.
    fn variable() -> Self {
        Self { kind: RecordKind::Variable, length: 0, count: 0, data: Vec::new() }
    }

    /// Makes a file with records of the same length. Blanks fill the last record. A file cannot be
    /// empty in CMS, thus it then gets a record with blanks.
    ///
    /// - `length`: the number of bytes in each record.
    /// - `data`: the records.
    fn fixed(length: usize, mut data: Vec<u8>) -> Self {
        let count = data.len().div_ceil(length).max(1);
        data.resize(count * length, BLANK);
        Self { kind: RecordKind::Fixed, length, count, data }
    }

    /// Adds a record to a file with records of different lengths.
    ///
    /// - `record`: the data. CMS does not permit a record without data.
    fn add(&mut self, record: &[u8]) -> io::Result<()> {
        let length = u16::try_from(record.len()).ok().filter(|&length| length != 0);
        let length = length.ok_or_else(|| {
            invalid(format!("a record has {} and not 1 to {MAXIMUM_RECORD} bytes", record.len()))
        })?;
        self.data.extend(length.to_be_bytes());
        self.data.extend(record);
        self.length = self.length.max(record.len());
        self.count += 1;
        Ok(())
    }

    /// Returns true if the records have the same length.
    pub fn is_fixed(&self) -> bool {
        self.kind == RecordKind::Fixed
    }

    /// Returns the length of each record, or that of the longest one.
    pub fn record_length(&self) -> usize {
        self.length
    }

    /// Returns the number of records.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Returns the number of units of 800 bytes.
    pub fn units(&self) -> usize {
        self.data.len().div_ceil(UNIT)
    }

    /// Gives each record to a function.
    ///
    /// - `take`: the function.
    pub fn read(&self, take: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        let incomplete = || invalid("the tape does not have all records of the file");
        let mut rest = &self.data[..];
        for _ in 0..self.count {
            let mut length = self.length;
            if !self.is_fixed() {
                let (field, data) = rest.split_at_checked(LENGTH_FIELD).ok_or_else(incomplete)?;
                (length, rest) = (half(field, 0).into(), data);
            }
            let (record, data) = rest.split_at_checked(length).ok_or_else(incomplete)?;
            take(record)?;
            rest = data;
        }
        Ok(())
    }
}

/// A file of CMS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmsFile {
    /// The name.
    pub name: String,
    /// The type.
    pub file_type: String,
    /// The letter of the disk, and a digit.
    pub mode: String,
    /// The time of the last change.
    pub modified: CmsTime,
    /// The data.
    pub records: Records,
}

impl CmsFile {
    /// Reads the block with the properties.
    ///
    /// - `format`: the format of the tape.
    /// - `block`: the block without its type.
    /// - `page`: the character sets.
    /// - `data`: the blocks with the data, without their types.
    fn from_block(
        format: CmsFormat,
        block: &[u8],
        page: &CodePage,
        data: Vec<u8>,
    ) -> io::Result<Self> {
        let fields = format.fields();
        // The command of CMS does not fill the block.
        let used = fields.length.min(fields.mode + 2);
        if block.len() < used {
            return Err(invalid("the block with the properties of a file is too short"));
        }
        let text = |start: usize, length: usize| {
            let mut text = block[start..start + length].to_vec();
            page.decode(&mut text);
            text.into_iter().map(char::from).collect::<String>().trim_end().to_owned()
        };
        let long =
            |start| (usize::from(half(block, start)) << 16) | usize::from(half(block, start + 2));
        let kind = match text(fields.format, 1).as_str() {
            "F" => RecordKind::Fixed,
            "V" => RecordKind::Variable,
            other => return Err(invalid(format!("the record format {other} does not exist"))),
        };
        let count = match &fields.extended {
            Some(extended) if long(extended.records) != 0 => long(extended.records),
            _ => half(block, fields.records).into(),
        };
        Ok(Self {
            name: text(fields.name, 8),
            file_type: text(fields.file_type, 8),
            mode: text(fields.mode, 2),
            modified: read_time(fields, block, &text(fields.year, 2)),
            records: Records { kind, length: long(fields.record_length), count, data },
        })
    }

    /// Makes the block with the properties.
    ///
    /// - `format`: the format of the tape.
    /// - `page`: the character sets.
    fn to_block(&self, format: CmsFormat, page: &CodePage) -> io::Result<Vec<u8>> {
        let (fields, records) = (format.fields(), &self.records);
        let mut block = vec![0; TYPE_LENGTH + fields.length];
        let (block_type, contents) = block.split_at_mut(TYPE_LENGTH);
        block_type.copy_from_slice(&format.properties_type());
        let mut set = |start: usize, bytes: &[u8]| {
            contents[start..start + bytes.len()].copy_from_slice(bytes);
        };
        let text = |text: &str, length: usize| {
            let mut field = format!("{text:length$}").into_bytes();
            page.encode(&mut field);
            field
        };
        set(fields.name, &text(&self.name, 8));
        set(fields.file_type, &text(&self.file_type, 8));
        for start in [Some(fields.mode), fields.second_mode].into_iter().flatten() {
            set(start, &text(&self.mode, 2));
        }
        set(fields.format, &text(if records.is_fixed() { "F" } else { "V" }, 1));
        set(fields.record_length, &(records.length as u32).to_be_bytes());

        let CmsTime { year, month, day, hour, minute, second } = self.modified;
        let short_year = (year % 100) as u8;
        set(fields.year, &text(&format!("{short_year:02}"), 2));
        set(fields.time, &[month, day, hour, minute].map(to_decimal));

        // The fields with two bytes contain the last bytes of a large number. Only the other
        // format has a field with the complete number.
        let count = records.count as u32;
        let blocks = records.data.len().div_ceil(format.block_length());
        if fields.extended.is_none() && (records.count > 0xFFFF || blocks > 0xFFFF) {
            return Err(invalid("the file has too many records for this format of the tape"));
        }
        set(fields.records, &(count as u16).to_be_bytes());
        set(fields.next_record, &(count as u16).wrapping_add(1).to_be_bytes());
        set(fields.next_record + 2, &1u16.to_be_bytes());
        set(fields.data_blocks, &(blocks as u16).to_be_bytes());
        if let Some(extended) = &fields.extended {
            let full = records.data.len() / format.block_length();
            let last = (records.data.len() % format.block_length()).div_ceil(UNIT);
            set(fields.flags, &[if year >= 2000 { SECOND_CENTURY } else { 0 }]);
            set(extended.last_units, &(last as u32).to_be_bytes());
            set(extended.last_units + 4, &(full as u32).to_be_bytes());
            set(extended.records, &count.to_be_bytes());
            set(extended.time, &[short_year, month, day, hour, minute, second].map(to_decimal));
        }
        Ok(block)
    }
}

/// Reads the time of the last change.
///
/// - `fields`: the positions of the properties.
/// - `block`: the block without its type.
/// - `short_year`: the last two digits of the year.
fn read_time(fields: &Fields, block: &[u8], short_year: &str) -> CmsTime {
    /// A smaller year is after 1999 also if the flag for the century is zero, because CMS is not
    /// older.
    const FIRST_YEAR: u8 = 60;
    let digits = |start: usize| from_decimal(block[start]);
    let extended = fields.extended.as_ref().map(|extended| extended.time);
    let (year, start, second) = match extended.filter(|&start| block[start..start + 6] != [0; 6]) {
        Some(start) => (digits(start), start + 1, digits(start + 5)),
        None => (short_year.parse().unwrap_or(0), fields.time, 0),
    };
    let is_second = block[fields.flags] & SECOND_CENTURY != 0 || year < FIRST_YEAR;
    CmsTime {
        year: if is_second { 2000 } else { 1900 } + u16::from(year),
        month: digits(start),
        day: digits(start + 1),
        hour: digits(start + 2),
        minute: digits(start + 3),
        second,
    }
}

/// Makes a byte with two decimal digits.
///
/// - `value`: a number less than 100.
fn to_decimal(value: u8) -> u8 {
    value / 10 * 16 + value % 10
}

/// Reads a byte with two decimal digits.
///
/// - `byte`: the byte.
fn from_decimal(byte: u8) -> u8 {
    (byte >> 4) * 10 + (byte & 0x0F)
}

/// A part of a tape of CMS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CmsItem {
    /// A file.
    File(CmsFile),
    /// A tape mark.
    Mark,
    /// A block that is not a part of a file.
    Unknown,
}

/// Reads the files of a tape. The blocks show the format of the tape.
pub struct CmsReader {
    tape: Tape,
    page: &'static CodePage,
    /// The last item that the reader got from the tape.
    item: Option<Item>,
    block: Vec<u8>,
    /// The reader already used the last item.
    is_used: bool,
    /// The number of tape marks without a block between them.
    marks: u32,
}

impl CmsReader {
    /// Opens a tape.
    ///
    /// - `path`: the name of the file.
    /// - `page`: the character sets of the host and of the guest.
    pub fn open(path: &Path, page: &'static CodePage) -> io::Result<Self> {
        let mut tape = Tape::open(path, page)?;
        tape.rewind();
        Ok(Self { tape, page, item: None, block: Vec::new(), is_used: true, marks: 0 })
    }

    /// Reads the next part. The result is `None` at the end of the tape, or after two tape marks.
    #[expect(clippy::should_implement_trait, reason = "the result can be an error")]
    pub fn next(&mut self) -> io::Result<Option<CmsItem>> {
        if self.marks == 2 {
            return Ok(None);
        }
        self.advance()?;
        self.is_used = true;
        match self.item {
            None => return Ok(None),
            Some(Item::Mark) => {
                self.marks += 1;
                return Ok(Some(CmsItem::Mark));
            }
            Some(Item::Block) => self.marks = 0,
        }
        let Some((block_type, contents)) = self.block.split_at_checked(TYPE_LENGTH) else {
            return Ok(Some(CmsItem::Unknown));
        };
        let (format, properties) = if block_type == CmsFormat::Vmfplc2.properties_type() {
            (CmsFormat::Vmfplc2, contents.to_vec())
        } else if block_type == CmsFormat::Tape.data_type() {
            self.is_used = false;
            (CmsFormat::Tape, Vec::new())
        } else {
            return Ok(Some(CmsItem::Unknown));
        };
        let data = self.data(format)?;
        if format == CmsFormat::Vmfplc2 {
            return CmsFile::from_block(format, &properties, self.page, data)
                .map(|file| Some(CmsItem::File(file)));
        }
        match self.block.strip_prefix(&format.properties_type()) {
            Some(properties) if self.item == Some(Item::Block) => {
                self.is_used = true;
                CmsFile::from_block(format, properties, self.page, data)
                    .map(|file| Some(CmsItem::File(file)))
            }
            _ => Err(invalid("the tape does not have the name of its last file")),
        }
    }

    /// Reads all blocks with data. The block after them stays for the next function.
    ///
    /// - `format`: the format of the tape.
    fn data(&mut self, format: CmsFormat) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        loop {
            self.advance()?;
            match self.block.strip_prefix(&format.data_type()) {
                Some(contents) if self.item == Some(Item::Block) => data.extend(contents),
                _ => return Ok(data),
            }
            self.is_used = true;
        }
    }

    /// Reads the next item from the tape if the last one is used.
    fn advance(&mut self) -> io::Result<()> {
        if self.is_used {
            self.item = self.tape.next(&mut self.block)?;
            self.is_used = false;
        }
        Ok(())
    }
}

/// Writes files to a new tape.
pub struct CmsWriter<'a> {
    image: &'a mut dyn TapeImage,
    page: &'static CodePage,
    format: CmsFormat,
}

impl CmsWriter<'_> {
    /// Makes a tape. Two tape marks show its end.
    ///
    /// - `path`: the name of the new file. A file that exists is an error.
    /// - `options`: the format of the file.
    /// - `format`: the format of the contents.
    /// - `page`: the character sets for the names.
    /// - `write`: writes the files.
    pub fn create<T>(
        path: &Path,
        options: TapeOptions,
        format: CmsFormat,
        page: &'static CodePage,
        write: impl FnOnce(&mut CmsWriter<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        write_new(path, options, page, |image| {
            let mut writer = CmsWriter { image, page, format };
            let result = write(&mut writer)?;
            writer.write_mark()?;
            writer.write_mark()?;
            Ok(result)
        })
    }

    /// Writes a tape mark.
    pub fn write_mark(&mut self) -> io::Result<()> {
        Ok(self.image.write(Item::Mark, &[])?)
    }

    /// Writes a file.
    ///
    /// - `file`: the file.
    pub fn write(&mut self, file: &CmsFile) -> io::Result<()> {
        let properties = file.to_block(self.format, self.page)?;
        if self.format == CmsFormat::Vmfplc2 {
            self.image.write(Item::Block, &properties)?;
        }
        let mut block = Vec::new();
        for data in file.records.data.chunks(self.format.block_length()) {
            block.clear();
            block.extend(self.format.data_type());
            block.extend(data);
            block.resize(TYPE_LENGTH + data.len().next_multiple_of(UNIT), 0);
            self.image.write(Item::Block, &block)?;
        }
        if self.format == CmsFormat::Tape {
            self.image.write(Item::Block, &properties)?;
        }
        Ok(())
    }
}
