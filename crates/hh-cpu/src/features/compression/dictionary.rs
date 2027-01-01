// SPDX-License-Identifier: QPL-1.0
// CMPSCDCT.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// Translated to Rust from cmpscdct.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The entries of compression and expansion dictionaries.
//!
//! Each entry has eight bytes. The names of the fields agree with the architecture
//! documents, but without abbreviations.

use super::DATA_EXCEPTION;
use crate::program::Trap;
use crate::search::equal_bytes;

/// Returns bits of an entry.
///
/// - `entry`: the entry.
/// - `start`: the number of the first bit. Bit 0 is on the left.
/// - `count`: the number of bits.
fn bits(entry: u64, start: u32, count: u32) -> usize {
    (entry << start >> (u64::BITS - count)) as usize
}

/// Characters that are in one entry, or in the two entries of a sibling descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Characters {
    /// The characters. The first is in the low byte. The bytes after the last character
    /// are not zero.
    bytes: u128,
    length: usize,
}

impl Characters {
    /// Reads characters from an entry.
    ///
    /// - `entry`: the entry.
    /// - `offset`: the number of bytes before the first character.
    /// - `length`: the number of characters.
    fn new(entry: u64, offset: usize, length: usize) -> Self {
        debug_assert!(offset + length <= 8);
        Self { bytes: (entry << (8 * offset)).swap_bytes().into(), length }
    }

    /// Adds the characters of a second entry, up to a total of 14.
    ///
    /// - `entry`: the entry, which contains characters only.
    /// - `start`: the number of characters that the first entry can contain.
    /// - `length`: the new number of characters.
    fn extend(&mut self, entry: u64, start: usize, length: usize) {
        self.bytes |= u128::from(entry.swap_bytes()) << (8 * start);
        self.length = length;
    }

    /// Returns the number of characters.
    pub fn len(self) -> usize {
        self.length
    }

    /// Returns eight bytes: the characters, and then other text. The first byte is in the
    /// low byte.
    ///
    /// - `text`: the text that follows the characters, in the same form.
    pub fn followed_by(self, text: u64) -> u64 {
        let end = 8 * self.length;
        self.bytes as u64 & ((1 << end) - 1) | text << end
    }

    /// Finds all characters that are equal to one character. Bit 0 of the result is on if
    /// the first character is equal, bit 1 for the second, and so on.
    ///
    /// - `character`: the character to find.
    #[inline(always)]
    pub fn equal_to(self, character: u8) -> u32 {
        equal_bytes(self.bytes, character) & ((1 << self.length) - 1)
    }

    /// Returns true if text starts with the characters.
    ///
    /// - `text`: eight bytes of text. The first is in the high byte.
    pub fn agree_with(self, text: u64) -> bool {
        let difference = self.bytes as u64 ^ text.swap_bytes();
        difference & ((1 << (8 * self.length)) - 1) == 0
    }
}

/// An entry of an expansion dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpansionEntry {
    /// The first characters of a symbol. No other entry comes before it.
    Complete { characters: Characters },
    /// The characters at an offset in a symbol. A different entry contains the
    /// characters before them.
    Partial { characters: Characters, offset: usize, preceding: usize },
}

impl ExpansionEntry {
    /// The maximum number of characters after the preceding characters.
    const MAXIMUM_PARTIAL: usize = 5;

    /// Decodes an entry. An entry that is not correct causes a data exception.
    ///
    /// - `entry`: the entry.
    pub fn decode(entry: u64) -> Result<Self, Trap> {
        match bits(entry, 0, 3) {
            0 => match bits(entry, 5, 3) {
                0 => Err(DATA_EXCEPTION),
                length => Ok(Self::Complete { characters: Characters::new(entry, 1, length) }),
            },
            length if length <= Self::MAXIMUM_PARTIAL => Ok(Self::Partial {
                characters: Characters::new(entry, 2, length),
                offset: bits(entry, 56, 8),
                preceding: bits(entry, 3, 13),
            }),
            _ => Err(DATA_EXCEPTION),
        }
    }
}

/// Characters that can come after a symbol, and the symbols that they make. The
/// architecture calls these symbols the children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Children {
    /// The first character of each child.
    pub characters: Characters,
    /// The index of the first child.
    pub first: usize,
    /// True if more children are in a sibling descriptor.
    pub has_more: bool,
    /// Bit 15 is on if the entry of the first child must be examined, bit 14 for the
    /// second child, and so on.
    examine: u16,
}

impl Children {
    /// Returns true if the program must examine the entry of a child. Other children
    /// have only one character, and no children.
    ///
    /// - `number`: the number of the child, from zero.
    pub fn must_examine(&self, number: usize) -> bool {
        self.examine << number & 0x8000 != 0
    }
}

/// An entry of a compression dictionary that describes a symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CompressionEntry {
    entry: u64,
    /// The number of children. If there are more children than the entry can contain, the
    /// number is one more than the children in the entry.
    child_count: usize,
    /// The number of additional characters.
    additional_count: usize,
}

impl CompressionEntry {
    /// The offset of the characters in the entry.
    const START: usize = 3;
    /// The number of characters in the entry.
    const SPACE: usize = 5;

    /// Examines an entry. An entry that is not correct causes a data exception.
    ///
    /// - `entry`: the entry.
    #[inline(always)]
    pub fn decode(entry: u64) -> Result<Self, Trap> {
        let child_count = bits(entry, 0, 3);
        let has_many = child_count > 1;
        // An entry with two or more children has zero or one additional character.
        let additional_count = if has_many { bits(entry, 10, 1) } else { bits(entry, 8, 3) };
        // The count is one more than the space if there is a sibling descriptor.
        if child_count + additional_count > Self::SPACE + usize::from(has_many) {
            return Err(DATA_EXCEPTION);
        }
        Ok(Self { entry, child_count, additional_count })
    }

    /// Returns the additional characters: the characters of the symbol after its first
    /// character. The preceding symbols do not contain them.
    pub fn additional(self) -> Characters {
        Characters::new(self.entry, Self::START, self.additional_count)
    }

    /// Returns true if other symbols start with this symbol.
    pub fn has_children(self) -> bool {
        self.child_count != 0
    }

    /// Returns the children.
    pub fn children(self) -> Children {
        let (count, additional) = (self.child_count, self.additional_count);
        let space = Self::SPACE - additional;
        Children {
            characters: Characters::new(self.entry, Self::START + additional, count.min(space)),
            first: bits(self.entry, 11, 13),
            has_more: count > space,
            examine: (self.entry << 3 >> 48) as u16,
        }
    }

    /// Returns the examine-child bits for the last two children of the first sibling
    /// descriptor. They are in the high bits.
    fn sibling_examine(self) -> u16 {
        (bits(self.entry, 8, 2) as u16) << 14
    }
}

/// The two formats of a sibling descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SiblingFormat {
    /// One entry with seven children or less.
    Short,
    /// One entry in the compression dictionary, and one in the expansion dictionary.
    /// Together they have 14 children or less.
    Long,
}

impl SiblingFormat {
    /// Decodes a sibling descriptor.
    ///
    /// - `entry`: the entry in the compression dictionary.
    /// - `index`: the index of the entry. The children come after it.
    /// - `parent`: the entry of the symbol, if this is its first sibling descriptor.
    /// - `second_entry`: reads the entry in the expansion dictionary. The function
    ///   calls it only if the first entry does not contain all characters.
    pub fn decode(
        self,
        entry: u64,
        index: usize,
        parent: Option<CompressionEntry>,
        second_entry: impl FnOnce() -> Result<u64, Trap>,
    ) -> Result<Children, Trap> {
        let (count_bits, maximum, start) = match self {
            Self::Short => (3, 7, 1),
            Self::Long => (4, 14, 2),
        };
        let count = bits(entry, 0, count_bits);
        let has_more = count == 0 || count == (1 << count_bits) - 1;
        let count = if has_more { maximum } else { count };
        let in_first_entry = 8 - start;
        let mut characters = Characters::new(entry, start, count.min(in_first_entry));
        if count > in_first_entry {
            characters.extend(second_entry()?, in_first_entry, count);
        }
        // The descriptor has no examine-child bits for its last two children. These
        // bits are in the entry of the symbol, or are always on.
        let own_bits = maximum - 2;
        let first_bits = (entry << count_bits >> 48) as u16 & !(0xFFFF >> own_bits);
        let last_bits = parent.map_or(0xC000, CompressionEntry::sibling_examine);
        Ok(Children {
            characters,
            first: index + 1,
            has_more,
            examine: first_bits | last_bits >> own_bits,
        })
    }
}
