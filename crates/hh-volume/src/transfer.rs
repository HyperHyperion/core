// SPDX-License-Identifier: QPL-1.0
// DASDISUP.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdisup.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Corrects the lists of programs in the supervisor library of OS/360.
//!
//! The programs that open and close a data set have many parts. Each part is a member of the
//! data set `SYS1.SVCLIB`. At its end, a part has a list of the parts that can follow it, with
//! their addresses on the disk. Thus the system starts a part without a search in the directory.
//! A copy of the library moves the members, and the addresses are then not correct. The program
//! IEHIOSUP of the system makes the same corrections.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;

use hh_devices::disk::track::records;
use hh_devices::disk::{self, Access, Disk, DiskError};
use hh_text::CodePage;

use crate::dataset::text;
use crate::{Member, Position, Volume, half, invalid};

/// The name of the library.
const LIBRARY: &str = "SYS1.SVCLIB";
/// The first parts that the corrections include.
const FIRST_PARTS: [&str; 13] = [
    "IGC0001I", "IGC0002{", "IGC0002A", "IGC0002B", "IGC0002C", "IGC0002I", "IGC0003A", "IGC0003B",
    "IGC0005E", "IGC0008A", "IGC0008F", "IGC0009C", "IGC0009D",
];
/// The start of the names of the other parts.
const OTHER_PARTS: [&str; 15] = [
    "IFG019", "IGG019", "IFG020", "IGG020", "IGG021", "IFG023", "IGG023", "IGG029", "IGG032",
    "IFG055", "IGG055", "IGG081", "IGG086", "IGG093", "IGG094",
];
/// The number of bytes in an entry of a list: two characters and the location.
const ENTRY: usize = 6;

/// The place of a part on the disk: two bytes with the track in the library, the record, and the
/// length in units of 8 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location(pub [u8; 4]);

impl fmt::Display for Location {
    /// Writes the hexadecimal digits.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08X}", u32::from_be_bytes(self.0))
    }
}

/// An entry in the list of a part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// The name of the part that has the list.
    pub from: String,
    /// The name of the part that can follow it.
    pub to: String,
    /// The location in the list.
    pub old: Location,
    /// The correct location. It is `None` if the library does not have the part.
    pub new: Option<Location>,
}

impl Transfer {
    /// Returns true if the entry must change.
    pub fn is_wrong(&self) -> bool {
        self.new.is_some_and(|new| new != self.old)
    }
}

/// The results for a library.
#[derive(Clone, Debug, Default)]
pub struct Corrections {
    /// The entries of all lists.
    pub transfers: Vec<Transfer>,
    /// The names of the parts with an error, and the reasons. Their lists do not change.
    pub problems: Vec<(String, String)>,
}

/// Corrects the lists of all parts in the library `SYS1.SVCLIB`. A part with an error does not
/// change.
///
/// - `path`: the name of the disk image.
/// - `shadows`: the name of the shadow files, which then get the changes.
/// - `page`: the character sets of the host and of the guest.
pub fn correct_transfers(
    path: &Path,
    shadows: Option<&Path>,
    page: &'static CodePage,
) -> io::Result<Corrections> {
    let mut volume = Volume::open(path, shadows, page)?;
    let library = volume.dataset(LIBRARY)?;
    let members = volume.members(&library)?;
    let parts: HashMap<_, _> = members
        .iter()
        .filter(|member| is_part(&member.name))
        .map(|member| (member.name.as_str(), Part::new(member)))
        .collect();
    let (mut corrections, mut changes) = (Corrections::default(), Vec::new());
    for member in members.iter().filter(|member| has_list(member)) {
        let Some(part) = parts.get(member.name.as_str()) else { continue };
        let result = part.as_ref().map_err(|reason| invalid(*reason)).and_then(|part| {
            if !part.is_one_block {
                return Err(invalid("the program has more than one block"));
            }
            let (track, data) = volume.block(&library, part.start)?;
            if data.len() != part.length {
                return Err(invalid("the length in the directory is not that of the program"));
            }
            Ok((track, part.start.record, read_list(&member.name, &data, &parts, page)?))
        });
        match result {
            Ok((track, record, list)) => {
                let wrong = list.iter().filter(|(_, transfer)| transfer.is_wrong());
                changes.extend(wrong.filter_map(|(position, transfer)| {
                    Some(Change { track, record, position: position + 2, new: transfer.new? })
                }));
                corrections.transfers.extend(list.into_iter().map(|(_, transfer)| transfer));
            }
            Err(error) => corrections.problems.push((member.name.clone(), error.to_string())),
        }
    }
    // Two programs must not have the files open when one of them writes.
    drop(volume);
    if !changes.is_empty() {
        write(path, shadows, &changes)?;
    }
    Ok(corrections)
}

/// Returns true if a member is one of the parts that the corrections include.
///
/// - `name`: the name of the member.
fn is_part(name: &str) -> bool {
    FIRST_PARTS.contains(&name) || OTHER_PARTS.iter().any(|start| name.starts_with(start))
}

/// Returns true if a part has a list. The seventh character of its name is then a digit.
///
/// - `member`: the part.
fn has_list(member: &Member) -> bool {
    !member.is_alias && member.name.as_bytes().get(6).is_some_and(u8::is_ascii_digit)
}

/// The data of the directory for a part.
struct Part {
    /// The position of its program.
    start: Position,
    /// The number of bytes in the program.
    length: usize,
    /// The program is one block on the disk.
    is_one_block: bool,
    location: Location,
}

impl Part {
    /// Reads the data of the directory. The error is the reason why no list can contain the
    /// location of the part.
    ///
    /// - `member`: the member.
    fn new(member: &Member) -> Result<Self, &'static str> {
        /// The bit of a program that is one block on the disk.
        const IS_ONE_BLOCK: u8 = 0x01;
        /// The number of bytes of the user field that the function reads.
        const LENGTH: usize = 15;
        /// The largest number of bytes that the location can contain.
        const LONGEST: usize = 0xFF * 8;
        let user = member.user.first_chunk::<LENGTH>().ok_or("the member is not a program")?;
        let [high, middle, low] = [user[10], user[11], user[12]].map(usize::from);
        let length = high << 16 | middle << 8 | low;
        if length == 0 || length > LONGEST || length % 8 != 0 {
            return Err("the length of the program is not correct");
        }
        let start = Position { track: half(user, 0).into(), record: user[2] };
        let is_one_block = user[8] & IS_ONE_BLOCK != 0 && length == usize::from(half(user, 13));
        let location = Location([user[0], user[1], user[2], (length / 8) as u8]);
        Ok(Self { start, length, is_one_block, location })
    }
}

/// Reads the list of a part. The first value of each entry is its position in the program.
///
/// - `name`: the name of the part.
/// - `program`: the program. Its last four bytes are the number of the supervisor call and the
///   position of the list, in units of 8 bytes.
/// - `parts`: all parts.
/// - `page`: the character sets.
fn read_list(
    name: &str,
    program: &[u8],
    parts: &HashMap<&str, Result<Part, &'static str>>,
    page: &CodePage,
) -> io::Result<Vec<(usize, Transfer)>> {
    /// The number of bytes after the last entry.
    const TAIL: usize = 4;
    /// Two zeros are at the end of the list, and two bytes of ones between its two sections.
    const END: [u8; 2] = [0; 2];
    const SECOND: [u8; 2] = [0xFF; 2];
    /// Two blanks are an entry without a part.
    const EMPTY: [u8; 2] = [0x40; 2];
    let incorrect = || invalid("the list of programs does not have a correct end");
    let (body, tail) = program.split_last_chunk::<TAIL>().ok_or_else(incorrect)?;
    let call = text(&tail[..3], page);
    // Some parts have a list with two sections. The names in the first one start with IFG.
    let has_two = name.starts_with("IFG")
        || (name.starts_with("IGC") && ["019", "020", "023", "055"].contains(&call.as_str()));
    let mut prefix = if has_two { "IFG" } else { "IGG" };
    let (mut list, mut position) = (Vec::new(), usize::from(tail[3]) * 8);
    loop {
        let suffix = *body.get(position..).and_then(<[u8]>::first_chunk).ok_or_else(incorrect)?;
        match suffix {
            END => return Ok(list),
            SECOND => {
                prefix = "IGG";
                position += SECOND.len();
                continue;
            }
            EMPTY => {}
            _ => {
                let entry = body.get(position..position + ENTRY).ok_or_else(incorrect)?;
                let to = format!("{prefix}{call}{}", text(&suffix, page));
                let new = match parts.get(to.as_str()) {
                    None => None,
                    Some(Ok(part)) => Some(part.location),
                    Some(Err(reason)) => return Err(invalid(format!("{to}: {reason}"))),
                };
                let old = Location([entry[2], entry[3], entry[4], entry[5]]);
                list.push((position, Transfer { from: name.to_owned(), to, old, new }));
            }
        }
        position += ENTRY;
    }
}

/// A change in a block of the disk.
struct Change {
    /// The number of the track from the start of the disk.
    track: u32,
    /// The number of the record.
    record: u8,
    /// The position in the data of the record.
    position: usize,
    new: Location,
}

/// Writes the changes to the disk.
///
/// - `path`, `shadows`: see [`correct_transfers`].
/// - `changes`: the changes.
fn write(path: &Path, shadows: Option<&Path>, changes: &[Change]) -> io::Result<()> {
    let host_error = |error| match error {
        DiskError::Host(error) => error,
        error => invalid(error.to_string()),
    };
    let store = disk::open(path, shadows, Access::ReadWrite)?;
    let heads = store.geometry().heads;
    let mut disk = Disk::new(store, Access::ReadWrite);
    for &Change { track, record, position, new: Location(new) } in changes {
        disk.select(track / heads, track % heads).map_err(host_error)?;
        let image = disk.track();
        let start = records(image)
            .find(|found| found.count.record == record)
            .and_then(|found| image.subslice_range(&found.data[position..position + new.len()]))
            .ok_or_else(|| invalid("a program is not at its address"))?;
        disk.change(start.into()).map_err(host_error)?.copy_from_slice(&new);
    }
    disk.close().map_err(host_error)
}
