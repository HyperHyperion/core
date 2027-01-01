// SPDX-License-Identifier: QPL-1.0

//! The translation-lookaside buffer: the saved results of address translation.

use super::Page;

/// The number of entries. It is a power of two.
const ENTRIES: usize = 1024;
/// The maximum generation. A block address has at least this number of zero bits.
const LAST_GENERATION: u64 = 0x7FF;

/// One saved result.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    /// The virtual address of the block, and the generation in the low bits. An empty
    /// entry has the generation 0.
    tag: u64,
    /// The designation of the address space.
    designation: u64,
    page: Page,
}

/// The saved results of address translation in one CPU.
///
/// Each virtual block has only one possible entry. An entry is valid only in its
/// generation. Thus [`LookasideBuffer::purge`] does not write all entries.
#[derive(Debug)]
pub(crate) struct LookasideBuffer {
    entries: Box<[Entry; ENTRIES]>,
    generation: u64,
    /// The number of bits in the offset of an address in its block.
    shift: u32,
}

impl LookasideBuffer {
    /// Makes an empty buffer.
    ///
    /// - `block_size`: the number of bytes in a block: 2048 or more.
    pub fn new(block_size: u64) -> Self {
        assert!(block_size > LAST_GENERATION && block_size.is_power_of_two());
        let entries = Box::new([Entry::default(); ENTRIES]);
        Self { entries, generation: 1, shift: block_size.trailing_zeros() }
    }

    /// Returns the number of the entry for a block.
    ///
    /// - `block`: the virtual address of the block.
    #[inline(always)]
    fn index(&self, block: u64) -> usize {
        (block >> self.shift) as usize % ENTRIES
    }

    /// Looks for a block.
    ///
    /// - `block`: the virtual address of the block.
    /// - `designation`: the designation of the address space.
    /// - `is_private`: true if the address space is private. It does not contain
    ///   common segments.
    #[inline(always)]
    pub fn find(&self, block: u64, designation: u64, is_private: bool) -> Option<Page> {
        let entry = &self.entries[self.index(block)];
        let is_same_space =
            if entry.page.is_common { !is_private } else { entry.designation == designation };
        (entry.tag == block | self.generation && is_same_space).then_some(entry.page)
    }

    /// Saves a result.
    ///
    /// - `block`: the virtual address of the block.
    /// - `designation`: the designation of the address space.
    /// - `page`: the result.
    pub fn insert(&mut self, block: u64, designation: u64, page: Page) {
        let index = self.index(block);
        self.entries[index] = Entry { tag: block | self.generation, designation, page };
    }

    /// Deletes all results.
    pub fn purge(&mut self) {
        if self.generation == LAST_GENERATION {
            // An entry of an old generation must not become valid again.
            self.entries.fill(Entry::default());
            self.generation = 0;
        }
        self.generation += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_common_page_is_in_all_spaces_that_are_not_private() {
        let mut buffer = LookasideBuffer::new(0x1000);
        buffer.insert(0x5000, 1, Page { frame: 0x9000, ..Page::default() });
        buffer.insert(0x6000, 1, Page { is_common: true, ..Page::default() });
        assert!(buffer.find(0x5000, 1, true).is_some());
        assert!(buffer.find(0x5000, 2, false).is_none());
        assert!(buffer.find(0x6000, 2, false).is_some());
        assert!(buffer.find(0x6000, 2, true).is_none());
        assert!(buffer.find(0x5000 + 0x1000 * ENTRIES as u64, 1, false).is_none());
    }

    #[test]
    fn no_result_returns_after_a_purge() {
        let mut buffer = LookasideBuffer::new(0x800);
        buffer.insert(0x800, 1, Page::default());
        for _ in 0..2 * LAST_GENERATION {
            buffer.purge();
            assert!(buffer.find(0x800, 1, false).is_none());
            assert!(buffer.find(0, 0, false).is_none());
        }
    }
}
