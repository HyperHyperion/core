// SPDX-License-Identifier: QPL-1.0
// CCKDDASD.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// CCKDDASD64.C (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// Translated to Rust from cckddasd.c and cckddasd64.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The free space in the file of a compressed disk image.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::Range;

use super::super::invalid;
use super::layout::{FreeTotals, Layout};

/// The smallest free space that stays in the file after a track used the other part of a larger
/// space. A smaller space is usually too small for a track.
const SMALLEST: u64 = 96;

/// The free space in a file. A new track gets the smallest space that is sufficient. In a test
/// with synthetic loads, the file was then smaller than with the first sufficient space.
#[derive(Debug)]
pub(super) struct FreeSpace {
    /// The length of each free space, by its position.
    by_position: BTreeMap<u64, u64>,
    /// The length and the position of each free space.
    by_length: BTreeSet<(u64, u64)>,
    /// The position after the last used byte.
    end: u64,
    /// The largest permitted end.
    limit: u64,
}

impl FreeSpace {
    /// Finds the free space between the used parts of a file.
    ///
    /// - `used`: the used parts, in any sequence. The first part starts at the start of the file.
    /// - `limit`: the largest permitted size of the file.
    pub(super) fn between(mut used: Vec<Range<u64>>, limit: u64) -> io::Result<Self> {
        let mut space =
            Self { by_position: BTreeMap::new(), by_length: BTreeSet::new(), end: 0, limit };
        used.sort_unstable_by_key(|part| (part.start, part.end));
        for part in used {
            if part.start < space.end {
                return Err(invalid("two parts of the disk image use the same space"));
            }
            if part.start > space.end {
                space.insert(space.end, part.start - space.end);
            }
            space.end = part.end;
        }
        Ok(space)
    }

    /// Returns the position after the last used byte.
    pub(super) fn end(&self) -> u64 {
        self.end
    }

    /// Takes a free space that is not at the end of the file. It returns the position and the
    /// length. The length can be larger than necessary, if the remaining part is too small for a
    /// different track.
    ///
    /// - `length`: the necessary number of bytes.
    /// - `longest`: the largest permitted length.
    pub(super) fn take(&mut self, length: u64, longest: u64) -> Option<(u64, u64)> {
        let complete = length..=(length + SMALLEST - 1).min(longest);
        let (found, position) = self
            .by_length
            .range((*complete.start(), 0)..=(*complete.end(), u64::MAX))
            .chain(self.by_length.range((length + SMALLEST, 0)..))
            .next()
            .copied()?;
        self.remove(position, found);
        if complete.contains(&found) {
            return Some((position, found));
        }
        self.insert(position + length, found - length);
        Some((position, length))
    }

    /// Makes the file longer, and returns the position of the new space. It is `None` if the file
    /// would be too large.
    ///
    /// - `length`: the number of bytes.
    pub(super) fn extend(&mut self, length: u64) -> Option<u64> {
        let position = self.end;
        self.end = position.checked_add(length).filter(|end| *end <= self.limit)?;
        Some(position)
    }

    /// Makes a used space free, and joins it with the free spaces before and after it.
    ///
    /// - `position`: the position in the file.
    /// - `length`: the number of bytes.
    pub(super) fn release(&mut self, mut position: u64, mut length: u64) {
        if let Some((&before, &size)) = self.by_position.range(..position).next_back()
            && before + size == position
        {
            self.remove(before, size);
            (position, length) = (before, size + length);
        }
        if let Some(&size) = self.by_position.get(&(position + length)) {
            self.remove(position + length, size);
            length += size;
        }
        if position + length == self.end {
            self.end = position;
        } else {
            self.insert(position, length);
        }
    }

    /// Returns the position and the length of each free space, in the sequence of the file.
    pub(super) fn list(&self) -> impl Iterator<Item = (u64, u64)> {
        self.by_position.iter().map(|(position, length)| (*position, *length))
    }

    /// Finds a place for the list of free spaces. This is a free space, or the end of the file. It
    /// is `None` if the file would be too large.
    ///
    /// - `layout`: the layout of the numbers.
    pub(super) fn place_for_list(&self, layout: Layout) -> Option<u64> {
        let length = (self.by_position.len() as u64 + 1) * layout.entry_length() as u64;
        let free = self.by_length.range((length, 0)..).next().map(|(_, position)| *position);
        free.or_else(|| (self.end + length <= self.limit).then_some(self.end))
    }

    /// Returns the numbers for the header.
    ///
    /// - `list`: the position of the list of free spaces.
    /// - `reserved`: the free bytes that the file reserves for tracks.
    pub(super) fn totals(&self, list: u64, reserved: u64) -> FreeTotals {
        FreeTotals {
            list,
            total: self.by_position.values().sum::<u64>() + reserved,
            largest: self.by_length.last().map_or(0, |(length, _)| *length),
            count: self.by_position.len() as u64,
            reserved,
        }
    }

    /// Adds a free space.
    ///
    /// - `position`: the position in the file.
    /// - `length`: the number of bytes.
    fn insert(&mut self, position: u64, length: u64) {
        self.by_position.insert(position, length);
        self.by_length.insert((length, position));
    }

    /// Removes a free space.
    ///
    /// - `position`: the position in the file.
    /// - `length`: the number of bytes.
    fn remove(&mut self, position: u64, length: u64) {
        self.by_position.remove(&position);
        self.by_length.remove(&(length, position));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the free spaces as a vector.
    ///
    /// - `space`: the free space.
    fn list(space: &FreeSpace) -> Vec<(u64, u64)> {
        space.list().collect()
    }

    #[test]
    fn the_space_between_the_used_parts_is_free() {
        let mut space = FreeSpace::between(vec![0..10, 500..600, 10..100], 10_000).unwrap();
        assert_eq!((list(&space), space.end()), (vec![(100, 400)], 600));
        assert_eq!(space.take(200, 200), Some((100, 200)));
        // The remaining part is too small for a different track.
        assert_eq!(space.take(150, 1000), Some((300, 200)));
        assert_eq!(space.take(1, 1000), None);
        assert!(FreeSpace::between(vec![0..10, 5..20], 10_000).is_err());
    }

    #[test]
    fn a_table_gets_the_exact_length() {
        let mut space = FreeSpace::between(vec![0..10, 210..220, 600..700], 10_000).unwrap();
        assert_eq!(space.take(190, 190), Some((220, 190)));
        assert_eq!(space.take(200, 200), Some((10, 200)));
    }

    #[test]
    fn adjacent_spaces_become_one() {
        let mut space = FreeSpace::between(std::iter::once(0..1000).collect(), 1100).unwrap();
        space.release(100, 100);
        space.release(300, 100);
        space.release(200, 100);
        assert_eq!(list(&space), [(100, 300)]);
        space.release(400, 600);
        assert_eq!((list(&space), space.end()), (vec![], 100));
        assert_eq!(space.extend(1000), Some(100));
        assert_eq!(space.extend(1), None);
    }
}
