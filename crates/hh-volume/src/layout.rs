// SPDX-License-Identifier: QPL-1.0
// DASDLOAD2.H  (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Additional credits:
//      Corrections to CVOL initialization logic by Jay Maynard
//      IEBCOPY native dataset support by Ronen Tzur
//      Standardized Messages by P. Gorlinsky
// Translated to Rust from dasdload2.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The description of a new disk with its data sets.
//!
//! The description is a text. The first line describes the disk. Each of the other lines
//! describes a data set:
//!
//! ```text
//! VOLUME TYPE [CYLINDERS [PROGRAM]]
//! NAME METHOD [FILE] [UNIT [PRIMARY [SECONDARY [DIRECTORY
//!     [ORGANIZATION [FORMAT [RECORD [BLOCK [KEY]]]]]]]]]
//! ```
//!
//! More words at the end of a line are a comment.

use std::io;
use std::path::{Path, PathBuf};
use std::str::{FromStr, SplitWhitespace};

use hh_devices::disk::model::DiskType;

use crate::dataset::NAME_LENGTH;
use crate::{Organization, RecordFormat, invalid};

/// The description of a new disk.
#[derive(Clone, Debug)]
pub struct Layout {
    /// The name of the volume.
    pub volume: String,
    /// The type and the model.
    pub disk_type: DiskType,
    /// The number of cylinders. Without it, the disk has the usual size.
    pub cylinders: Option<u32>,
    /// The file with the program that the processor loads from the disk.
    pub program: Option<PathBuf>,
    /// The data sets in the sequence that they have on the disk.
    pub datasets: Vec<NewDataset>,
}

/// The description of a new data set.
#[derive(Clone, Debug)]
pub struct NewDataset {
    /// The number of the line in the text.
    pub line: usize,
    /// The name.
    pub name: String,
    /// The contents.
    pub contents: Contents,
    /// The space on the disk.
    pub space: Space,
    /// The properties of the records.
    pub attributes: Attributes,
}

/// The contents of a new data set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Contents {
    /// `XMIT`: the members from a file that the command TRANSMIT made.
    Transmission(PathBuf),
    /// `VS`: the members from a file that the program IEBCOPY made.
    Unload(PathBuf),
    /// `SEQ`: the records from a file. All have the same length.
    Records(PathBuf),
    /// `EMPTY`: no data. A partitioned data set gets an empty directory.
    Empty,
    /// `DIP`: the start of the error log of the operating system.
    ErrorLog,
    /// `CVOL`: a catalog of OS/360 with the entries that the system needs to start.
    Catalog,
    /// `VTOC`: the place for the table of contents. This is not a data set.
    TableOfContents,
}

impl Contents {
    /// Returns the name of the file with the data, if there is one.
    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::Transmission(path) | Self::Unload(path) | Self::Records(path) => Some(path),
            Self::Empty | Self::ErrorLog | Self::Catalog | Self::TableOfContents => None,
        }
    }
}

/// The unit for the space of a data set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    /// A track.
    #[default]
    Track,
    /// A cylinder. The data set then starts at the first track of a cylinder.
    Cylinder,
}

/// The space for a data set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// The unit of the quantities.
    pub unit: Unit,
    /// The smallest size.
    pub primary: u32,
    /// The size of an addition, if a program needs more space later.
    pub secondary: u32,
    /// The number of blocks in the directory of an empty data set.
    pub directory: u32,
}

impl Default for Space {
    fn default() -> Self {
        Self { unit: Unit::Track, primary: 1, secondary: 0, directory: 0 }
    }
}

/// The properties of the records in a data set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    /// The organization.
    pub organization: Organization,
    /// The format of the records.
    pub format: RecordFormat,
    /// The number of bytes in a record.
    pub record_length: u16,
    /// The number of bytes in a block.
    pub block_length: u16,
    /// The number of bytes in a key.
    pub key_length: u8,
}

impl Default for Attributes {
    fn default() -> Self {
        Self {
            organization: Organization::Unknown,
            format: 0.into(),
            record_length: 0,
            block_length: 0,
            key_length: 0,
        }
    }
}

impl FromStr for Layout {
    type Err = io::Error;

    /// Reads a description. A line that is empty or that starts with `#` or `*` has no effect.
    ///
    /// - `text`: the description.
    fn from_str(text: &str) -> io::Result<Self> {
        /// The character that ends a text of MS-DOS.
        const END: char = '\u{1A}';
        let text = text.split(END).next().unwrap_or_default();
        let mut lines = (1..)
            .zip(text.lines())
            .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with(['#', '*']));
        let (number, first) = lines.next().ok_or_else(|| invalid("the description is empty"))?;
        let mut layout = read_disk(first).map_err(|error| in_line(number, &error))?;
        for (number, line) in lines {
            let dataset = read_dataset(number, line).map_err(|error| in_line(number, &error))?;
            layout.datasets.push(dataset);
        }
        Ok(layout)
    }
}

/// Adds the number of a line to an error.
///
/// - `number`: the number of the line, from 1.
/// - `error`: the error.
pub(crate) fn in_line(number: usize, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("line {number}: {error}"))
}

/// Reads the line with the disk.
///
/// - `line`: the line.
fn read_disk(line: &str) -> io::Result<Layout> {
    let mut words = line.split_whitespace();
    let volume = words.next().unwrap_or_default().to_uppercase();
    let name = words.next().ok_or_else(|| invalid("the disk type is missing"))?;
    let disk_type = DiskType::named(name)
        .ok_or_else(|| invalid(format!("the disk type {name} does not exist")))?;
    let cylinders = match words.next() {
        None | Some("*") => None,
        Some(word) => Some(number(word)?).filter(|number| *number != 0),
    };
    let program = words.next().map(PathBuf::from);
    Ok(Layout { volume, disk_type, cylinders, program, datasets: Vec::new() })
}

/// Reads the line with a data set.
///
/// - `line_number`: the number of the line.
/// - `line`: the line.
fn read_dataset(line_number: usize, line: &str) -> io::Result<NewDataset> {
    let mut words = line.split_whitespace();
    let name = words.next().unwrap_or_default().to_uppercase();
    if name.chars().count() > NAME_LENGTH {
        return Err(invalid(format!("the name {name} has more than {NAME_LENGTH} characters")));
    }
    let method = words.next().ok_or_else(|| invalid("the method is missing"))?;
    let mut file = || {
        words.next().map(PathBuf::from).ok_or_else(|| invalid("the name of the file is missing"))
    };
    let contents = match method.to_ascii_uppercase().as_str() {
        "XMIT" => Contents::Transmission(file()?),
        "VS" => Contents::Unload(file()?),
        "SEQ" => Contents::Records(file()?),
        "EMPTY" => Contents::Empty,
        "DIP" => Contents::ErrorLog,
        "CVOL" => Contents::Catalog,
        "VTOC" => Contents::TableOfContents,
        _ => return Err(invalid(format!("the method {method} does not exist"))),
    };
    let mut space = Space::default();
    if let Some(word) = words.next() {
        space.unit = match word.to_ascii_uppercase().as_str() {
            "TRK" => Unit::Track,
            "CYL" => Unit::Cylinder,
            _ => return Err(invalid(format!("the unit {word} is not TRK or CYL"))),
        };
    }
    set(&mut space.primary, &mut words, number)?;
    set(&mut space.secondary, &mut words, number)?;
    set(&mut space.directory, &mut words, number)?;
    let mut attributes = Attributes::default();
    set(&mut attributes.organization, &mut words, str::parse)?;
    set(&mut attributes.format, &mut words, str::parse)?;
    set(&mut attributes.record_length, &mut words, number)?;
    set(&mut attributes.block_length, &mut words, number)?;
    set(&mut attributes.key_length, &mut words, number)?;
    Ok(NewDataset { line: line_number, name, contents, space, attributes })
}

/// Reads the next word into a field, if the line has one.
///
/// - `field`: the field.
/// - `words`: the rest of the line.
/// - `read`: reads the value.
fn set<T>(
    field: &mut T,
    words: &mut SplitWhitespace<'_>,
    read: impl FnOnce(&str) -> io::Result<T>,
) -> io::Result<()> {
    if let Some(word) = words.next() {
        *field = read(word)?;
    }
    Ok(())
}

/// Reads a number.
///
/// - `word`: the number in decimal digits.
fn number<T: FromStr>(word: &str) -> io::Result<T> {
    word.parse().map_err(|_| invalid(format!("the number {word} is not correct")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_has_a_disk_and_data_sets() {
        let text = "# comment\n\nsysres 2314 * ipl.rdr\r\n\
            sys1.maclib xmit maclib.xmi\n\
            * comment\n\
            sys1.jobq empty cyl 2 1 5 da fbs 176 352 4\n\
            sysvtoc vtoc trk 5\n\u{1A}sys1.old dip";
        let layout: Layout = text.parse().unwrap();
        assert_eq!((layout.volume.as_str(), layout.disk_type.name()), ("SYSRES", "2314-1"));
        assert_eq!((layout.cylinders, layout.program), (None, Some("ipl.rdr".into())));
        let [library, queue, contents] = <[NewDataset; 3]>::try_from(layout.datasets).unwrap();
        assert_eq!((library.line, library.name.as_str()), (4, "SYS1.MACLIB"));
        assert_eq!(library.contents, Contents::Transmission("maclib.xmi".into()));
        assert_eq!(library.space, Space::default());
        assert_eq!(library.attributes, Attributes::default());
        let space = Space { unit: Unit::Cylinder, primary: 2, secondary: 1, directory: 5 };
        assert_eq!(queue.space, space);
        assert_eq!(queue.attributes.format.to_string(), "FBS");
        let attributes = Attributes {
            organization: Organization::Direct,
            format: queue.attributes.format,
            record_length: 176,
            block_length: 352,
            key_length: 4,
        };
        assert_eq!(queue.attributes, attributes);
        assert_eq!((contents.contents, contents.space.primary), (Contents::TableOfContents, 5));
        let layout: Layout = "a 3390-3 100".parse().unwrap();
        assert_eq!(layout.cylinders, Some(100));
    }

    #[test]
    fn an_error_has_the_number_of_the_line() {
        for (text, message) in [
            ("", "the description is empty"),
            ("a", "line 1: the disk type is missing"),
            ("a 1234", "line 1: the disk type 1234 does not exist"),
            ("a 3390 x", "line 1: the number x is not correct"),
            ("a 3390\n\nb", "line 3: the method is missing"),
            ("a 3390\nb copy", "line 2: the method copy does not exist"),
            ("a 3390\nb seq", "line 2: the name of the file is missing"),
            ("a 3390\nb empty blk", "line 2: the unit blk is not TRK or CYL"),
            ("a 3390\nb empty trk 1 0 0 xx", "line 2: the organization xx does not exist"),
            ("a 3390\nb empty trk 1 0 0 ps xb", "line 2: the record format xb does not exist"),
            ("a 3390\nb empty trk 1 0 0 ps f 80 80 256", "line 2: the number 256 is not correct"),
        ] {
            assert_eq!(text.parse::<Layout>().unwrap_err().to_string(), message);
        }
    }
}
