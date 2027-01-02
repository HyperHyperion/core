// SPDX-License-Identifier: QPL-1.0
// DASDCAT.C    (C) Copyright Roger Bowler, 1999-2012
// Vast swathes copied from dasdpdsu.c (C) Copyright Roger Bowler, 1999-2009
// Changes and additions Copyright 2000-2009 by Malcolm Beattie
// DASDPDSU.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdcat.c and dasdpdsu.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The directory of a partitioned data set.

use std::io;

use hh_text::CodePage;

use crate::dataset::text;
use crate::{Position, half, invalid};

/// The number of bytes in the name of a member.
const NAME_LENGTH: usize = 8;
/// The number of bytes in an entry without the data of the user.
const ENTRY_LENGTH: usize = 12;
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
    /// The bits of the last byte of an entry: an alias, and the number of half words of the user.
    const ALIAS: u8 = 0x80;
    const USER_LENGTH: u8 = 0x1F;
    let damaged = || invalid("the directory is not correct");
    if block.len() < 2 {
        return Err(damaged());
    }
    let mut rest = block.get(2..half(block, 0).into()).ok_or_else(damaged)?;
    while !rest.is_empty() {
        if rest.starts_with(&END) {
            return Ok(true);
        }
        let (entry, after) = rest.split_at_checked(ENTRY_LENGTH).ok_or_else(damaged)?;
        let flags = entry[ENTRY_LENGTH - 1];
        let user_length = 2 * usize::from(flags & USER_LENGTH);
        let (user, after) = after.split_at_checked(user_length).ok_or_else(damaged)?;
        members.push(Member {
            name: text(&entry[..NAME_LENGTH], page),
            is_alias: flags & ALIAS != 0,
            start: Position { track: half(entry, NAME_LENGTH).into(), record: entry[10] },
            user: user.to_vec(),
        });
        rest = after;
    }
    Ok(false)
}
