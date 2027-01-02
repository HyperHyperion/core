// SPDX-License-Identifier: QPL-1.0

//! The saved results of the storage checks.
//!
//! Before each access, a CPU does address translation, prefixing and protection, and records the
//! access in the storage key. The result is the same for the next access to the block, if
//! nothing changed. Thus the CPU saves the result, and does the checks again only after one of
//! these events:
//!
//! - The PSW selects a different address space or access key. Each result contains these bits
//!   of the PSW. See [`Psw::access_rules`].
//! - The CPU purges its lookaside buffer, or changes its prefix or a control register for
//!   translation or protection. The CPU then calls [`AccessBuffer::purge`].
//! - A CPU changes a storage key. [`StorageKeys::version`](hh_storage::StorageKeys::version)
//!   then has a different value.

use std::marker::PhantomData;

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
#[cfg(doc)]
use crate::psw::Psw;

/// The number of entries. It is a power of two.
const ENTRIES: usize = 256;
/// The maximum generation. A block address has at least this number of zero bits.
const LAST_GENERATION: u64 = 0x7FF;
/// The bit of [`Entry::place`] that permits a store. A block address has this bit off.
const CAN_STORE: u64 = 1;
/// A value that [`Psw::access_rules`] cannot return.
const NO_RULES: u32 = u32::MAX;

/// The result for one block.
#[derive(Clone, Copy, Debug, Default)]
#[repr(align(32))]
struct Entry {
    /// The logical address of the block, and the generation in the low bits. An empty entry
    /// has the generation 0.
    tag: u64,
    /// The absolute address of the block, and [`CAN_STORE`]. An entry always permits a fetch.
    place: u64,
    /// See [`Psw::access_rules`].
    rules: u32,
}

/// The block that contains the current instructions.
#[derive(Clone, Copy, Debug)]
struct CodeBlock {
    /// The logical address.
    start: u64,
    /// The absolute address.
    place: u64,
    /// See [`Psw::access_rules`]. It is [`NO_RULES`] if the CPU does not know the block.
    rules: u32,
}

/// The saved results of the storage checks in one CPU.
///
/// - `A`: the architecture. It gives the number of bytes that one storage key controls.
#[derive(Debug)]
pub(crate) struct AccessBuffer<A> {
    entries: Box<[Entry; ENTRIES]>,
    generation: u64,
    /// The version of the storage keys for which the entries are valid.
    keys: u32,
    code: CodeBlock,
    architecture: PhantomData<fn() -> A>,
}

impl<A: Arch> AccessBuffer<A> {
    /// The number of bytes that one storage key controls.
    const BLOCK_SIZE: u64 = {
        assert!(Cpu::<A>::BLOCK_SIZE > LAST_GENERATION);
        Cpu::<A>::BLOCK_SIZE
    };

    /// Makes an empty buffer.
    pub fn new() -> Self {
        Self {
            entries: Box::new([Entry::default(); ENTRIES]),
            generation: 1,
            keys: 0,
            code: CodeBlock { start: 0, place: 0, rules: NO_RULES },
            architecture: PhantomData,
        }
    }

    /// Returns the number of the entry for a block.
    ///
    /// - `address`: a logical address in the block.
    #[inline(always)]
    fn index(address: u64) -> usize {
        (address / Self::BLOCK_SIZE) as usize % ENTRIES
    }

    /// Returns the absolute address of an operand, if the CPU is permitted to access its block.
    ///
    /// - `address`: the logical address.
    /// - `rules`: see [`Psw::access_rules`].
    /// - `keys`: the version of the storage keys.
    /// - `access`: the type of access.
    #[inline(always)]
    pub fn find(&self, address: u64, rules: u32, keys: u32, access: Access) -> Option<u64> {
        let entry = &self.entries[Self::index(address)];
        let offset = address % Self::BLOCK_SIZE;
        let is_valid = entry.tag == ((address - offset) | self.generation)
            && entry.rules == rules
            && self.keys == keys
            && (access == Access::Fetch || entry.place & CAN_STORE != 0);
        is_valid.then_some((entry.place & !CAN_STORE) + offset)
    }

    /// Saves the result for the block of an operand.
    ///
    /// - `address`, `rules`, `access`: see [`AccessBuffer::find`].
    /// - `keys`: the version of the storage keys before the checks.
    /// - `absolute`: the absolute address of the operand.
    pub fn insert(&mut self, address: u64, rules: u32, keys: u32, access: Access, absolute: u64) {
        if self.keys != keys {
            self.purge();
            self.keys = keys;
        }
        let can_store = if access == Access::Store { CAN_STORE } else { 0 };
        self.entries[Self::index(address)] = Entry {
            tag: address & !(Self::BLOCK_SIZE - 1) | self.generation,
            place: absolute & !(Self::BLOCK_SIZE - 1) | can_store,
            rules,
        };
    }

    /// Returns the absolute address of an instruction, if the CPU knows its block. The block
    /// contains the next 6 bytes. The result is `None` for an odd address.
    ///
    /// - `address`: the logical address of the instruction.
    /// - `rules`: see [`Psw::access_rules`].
    #[inline(always)]
    pub fn find_code(&self, address: u64, rules: u32) -> Option<u64> {
        let offset = address.wrapping_sub(self.code.start);
        // The rotation moves the low bit to the high bit. Thus one comparison also finds an
        // odd address.
        let is_in_block = offset.rotate_right(1) <= (Self::BLOCK_SIZE - 6) / 2;
        (is_in_block && self.code.rules == rules).then(|| self.code.place + offset)
    }

    /// Saves the block that contains the current instructions.
    ///
    /// - `address`, `rules`: see [`AccessBuffer::find_code`].
    /// - `absolute`: the absolute address of the instruction.
    #[inline]
    pub fn insert_code(&mut self, address: u64, rules: u32, absolute: u64) {
        let (start, place) =
            (address & !(Self::BLOCK_SIZE - 1), absolute & !(Self::BLOCK_SIZE - 1));
        self.code = CodeBlock { start, place, rules };
    }

    /// Deletes the block with the instructions. Do this at regular intervals, because
    /// [`AccessBuffer::find_code`] does not examine the version of the storage keys.
    pub fn purge_code(&mut self) {
        self.code.rules = NO_RULES;
    }

    /// Deletes all results.
    pub fn purge(&mut self) {
        self.purge_code();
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

    type Buffer = AccessBuffer<crate::arch::Esa390>;

    #[test]
    fn an_entry_is_valid_for_its_rules_only() {
        let mut buffer = Buffer::new();
        buffer.insert(0x5008, 1, 0, Access::Fetch, 0x9008);
        assert_eq!(buffer.find(0x5FFF, 1, 0, Access::Fetch), Some(0x9FFF));
        assert_eq!(buffer.find(0x5000, 1, 0, Access::Store), None);
        assert_eq!(buffer.find(0x5000, 2, 0, Access::Fetch), None);
        assert_eq!(buffer.find(0x5000, 1, 1, Access::Fetch), None);
        assert_eq!(buffer.find(0x5000 + 0x1000 * ENTRIES as u64, 1, 0, Access::Fetch), None);
        buffer.insert(0x5008, 1, 0, Access::Store, 0x9008);
        assert_eq!(buffer.find(0x5010, 1, 0, Access::Store), Some(0x9010));
        // A new version of the keys deletes the results of the old version.
        buffer.insert(0x7000, 1, 1, Access::Fetch, 0x7000);
        assert_eq!(buffer.find(0x5010, 1, 1, Access::Fetch), None);
    }

    #[test]
    fn no_result_returns_after_a_purge() {
        let mut buffer = Buffer::new();
        buffer.insert(0x1000, 0, 0, Access::Store, 0x1000);
        for _ in 0..2 * LAST_GENERATION {
            buffer.purge();
            assert_eq!(buffer.find(0x1000, 0, 0, Access::Fetch), None);
            assert_eq!(buffer.find(0, 0, 0, Access::Fetch), None);
        }
    }

    #[test]
    fn the_block_of_the_instructions_has_limits() {
        let mut buffer = Buffer::new();
        for address in [0, 1, 2, u64::MAX] {
            assert_eq!(buffer.find_code(address, 0), None);
        }
        buffer.insert_code(0x5010, 3, 0x9010);
        for (address, place) in [
            (0x5000, Some(0x9000)),
            (0x5FFA, Some(0x9FFA)),
            (0x5FFC, None),
            (0x4FFE, None),
            (0x5001, None),
            (0x6000, None),
        ] {
            assert_eq!(buffer.find_code(address, 3), place, "{address:X}");
        }
        assert_eq!(buffer.find_code(0x5000, 2), None);
    }
}
