// SPDX-License-Identifier: QPL-1.0
// DASDCAT.C    (C) Copyright Roger Bowler, 1999-2012
// Vast swathes copied from dasdpdsu.c (C) Copyright Roger Bowler, 1999-2009
// Changes and additions Copyright 2000-2009 by Malcolm Beattie
// DASDPDSU.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdcat.c and dasdpdsu.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The directory of a partitioned data set.

use std::io;
use std::ops::Range;

use hh_text::CodePage;

use crate::dataset::text;
use crate::{Position, half, invalid};

/// The number of bytes in the name of a member.
pub(crate) const NAME_LENGTH: usize = 8;
/// The number of bytes in an entry without the data of the user.
pub(crate) const ENTRY_LENGTH: usize = 12;
/// The name after the last member.
const END: [u8; NAME_LENGTH] = [0xFF; NAME_LENGTH];

/// A member of a partitioned data set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// The name.
    pub name: String,
    /// The name is a second name of a different member.
    pub is_alias: bool,
    /// The first block.
    pub start: Position,
    /// The data that the program of the user put into the directory.
    pub user: Vec<u8>,
}

/// The bits of the last byte of an entry: an alias, the number of addresses at the start of the
/// user data, and the number of half words in the user data.
pub(crate) const ALIAS: u8 = 0x80;
pub(crate) const USER_ADDRESSES: u8 = 0x60;
const USER_LENGTH: u8 = 0x1F;

/// Finds the entries in a block of a directory. The second value is true if the last member of the
/// directory is in the block.
///
/// - `block`: the data of the block.
pub(crate) fn entries(block: &[u8]) -> io::Result<(Vec<Range<usize>>, bool)> {
    let damaged = || invalid("the directory is not correct");
    let end = block.first_chunk().map(|bytes| u16::from_be_bytes(*bytes).into());
    let used = end.and_then(|end: usize| block.get(..end)).ok_or_else(damaged)?;
    let (mut entries, mut start) = (Vec::new(), 2);
    while start < used.len() {
        if used[start..].starts_with(&END) {
            return Ok((entries, true));
        }
        let flags = used.get(start + ENTRY_LENGTH - 1).ok_or_else(damaged)?;
        let end = start + ENTRY_LENGTH + 2 * usize::from(flags & USER_LENGTH);
        if end > used.len() {
            return Err(damaged());
        }
        entries.push(start..end);
        start = end;
    }
    // A block without a length field is not correct.
    if used.len() < 2 { Err(damaged()) } else { Ok((entries, false)) }
}

/// Reads a block of a directory, and adds its members to a list. It returns true after the last
/// member of the directory.
///
/// - `block`: the data of the block.
/// - `members`: the list.
/// - `page`: the character sets of the host and of the guest.
pub(crate) fn read_block(
    block: &[u8],
    members: &mut Vec<Member>,
    page: &CodePage,
) -> io::Result<bool> {
    let (entries, is_last) = entries(block)?;
    members.extend(entries.into_iter().map(|entry| {
        let entry = &block[entry];
        Member {
            name: text(&entry[..NAME_LENGTH], page),
            is_alias: entry[ENTRY_LENGTH - 1] & ALIAS != 0,
            start: Position { track: half(entry, NAME_LENGTH).into(), record: entry[10] },
            user: entry[ENTRY_LENGTH..].to_vec(),
        }
    }));
    Ok(is_last)
}
