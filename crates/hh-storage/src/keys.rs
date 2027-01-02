// SPDX-License-Identifier: QPL-1.0
// SKEY.H       (C) Copyright "Fish" (David B. Trout), 2021
// Translated to Rust from skey.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Storage keys.
//!
//! S/370 can have one key for each 2K block. Later architectures have one key for
//! each 4K block. The array always holds one key for each 2K block, so that the
//! architecture can change while the guest configuration stays the same. A 4K
//! block then has two keys in the array, and [`KeyBlock::FourK`] combines them.

use std::fmt;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

/// The number of address bits in a 2K block.
const BLOCK_SHIFT: u32 = 11;

/// The contents of one storage key.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct StorageKey(u8);

impl StorageKey {
    /// The access-control bits.
    pub const ACCESS_CONTROL: u8 = 0xF0;
    /// The fetch-protection bit.
    pub const FETCH_PROTECTION: u8 = 0x08;
    /// The reference bit.
    pub const REFERENCE: u8 = 0x04;
    /// The change bit.
    pub const CHANGE: u8 = 0x02;

    /// Makes a storage key. It ignores bit 7, which the architecture does not use.
    ///
    /// - `bits`: the key as the guest sees it.
    pub const fn new(bits: u8) -> Self {
        Self(bits & 0xFE)
    }

    /// Returns the key as the guest sees it.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns the access-control bits, in the high four bits of the byte.
    pub const fn access_control(self) -> u8 {
        self.0 & Self::ACCESS_CONTROL
    }

    /// Returns true if fetch protection applies to the block.
    pub const fn is_fetch_protected(self) -> bool {
        self.0 & Self::FETCH_PROTECTION != 0
    }
}

impl fmt::Debug for StorageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StorageKey({:02X})", self.0)
    }
}

/// The size of the block that one key controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyBlock {
    /// Each 2K block has a key.
    TwoK,
    /// Each 4K block has a key.
    FourK,
}

/// The storage keys of main storage.
///
/// Each method that takes an address panics if main storage does not contain it.
/// The caller must check the address first, because the access to the bytes
/// makes the same check.
pub struct StorageKeys {
    blocks: Box<[AtomicU8]>,
    /// See [`StorageKeys::version`].
    version: AtomicU32,
}

impl StorageKeys {
    /// Makes keys that are all zero.
    ///
    /// - `storage_size`: the number of bytes of main storage.
    pub(crate) fn new(storage_size: u64) -> Self {
        let count = (storage_size >> BLOCK_SHIFT) as usize;
        let blocks = (0..count).map(|_| AtomicU8::new(0)).collect();
        Self { blocks, version: AtomicU32::new(0) }
    }

    /// Returns a number that changes when a program changes a key or sets a reference bit to
    /// zero. A CPU that saves the result of a storage check compares it.
    #[inline(always)]
    pub fn version(&self) -> u32 {
        self.version.load(Ordering::Acquire)
    }

    /// Tells the CPUs that a key changed.
    fn change_version(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    /// Returns the array elements that hold the key of a block.
    ///
    /// - `address`: an absolute address in the block.
    /// - `block`: the size of the block.
    #[inline(always)]
    fn elements(&self, address: u64, block: KeyBlock) -> &[AtomicU8] {
        let index = (address >> BLOCK_SHIFT) as usize;
        match block {
            KeyBlock::TwoK => &self.blocks[index..=index],
            KeyBlock::FourK => &self.blocks[index & !1..=index | 1],
        }
    }

    /// Returns the key of a block.
    ///
    /// For a 4K block, the access-control bits come from the first 2K block. Each
    /// other bit is one if it is one in one or both of the 2K blocks.
    ///
    /// - `address`: an absolute address in the block.
    /// - `block`: the size of the block.
    #[inline]
    pub fn get(&self, address: u64, block: KeyBlock) -> StorageKey {
        let (first, rest) = self.elements(address, block).split_first().expect("a block has a key");
        rest.iter().fold(StorageKey(first.load(Ordering::Acquire)), |key, other| {
            StorageKey(key.0 | other.load(Ordering::Acquire) & !StorageKey::ACCESS_CONTROL)
        })
    }

    /// Replaces the key of a block.
    ///
    /// - `address`: an absolute address in the block.
    /// - `block`: the size of the block.
    /// - `key`: the new key.
    #[inline]
    pub fn set(&self, address: u64, block: KeyBlock, key: StorageKey) {
        for element in self.elements(address, block) {
            element.store(key.0, Ordering::Release);
        }
        self.change_version();
    }

    /// Records a fetch or a store in the reference and change bits of a block.
    ///
    /// - `address`: an absolute address in the block.
    /// - `block`: the size of the block.
    /// - `changed`: true for a store, false for a fetch.
    #[inline]
    pub fn record_access(&self, address: u64, block: KeyBlock, changed: bool) {
        let bits = StorageKey::REFERENCE | if changed { StorageKey::CHANGE } else { 0 };
        for element in self.elements(address, block) {
            // Most accesses find the bits already set. A load is much faster than
            // an atomic update, and it does not take the cache line from other CPUs.
            if element.load(Ordering::Relaxed) & bits != bits {
                element.fetch_or(bits, Ordering::AcqRel);
            }
        }
    }

    /// Sets bits of the key of a block to zero.
    ///
    /// - `address`: an absolute address in the block.
    /// - `block`: the size of the block.
    /// - `bits`: the bits to set to zero, such as [`StorageKey::REFERENCE`].
    #[inline]
    pub fn reset_bits(&self, address: u64, block: KeyBlock, bits: u8) {
        for element in self.elements(address, block) {
            element.fetch_and(!bits, Ordering::AcqRel);
        }
        self.change_version();
    }

    /// Sets all keys to zero.
    pub fn clear(&self) {
        for element in &self.blocks {
            element.store(0, Ordering::Release);
        }
        self.change_version();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_k_blocks_are_independent() {
        let keys = StorageKeys::new(8192);
        keys.set(0x7FF, KeyBlock::TwoK, StorageKey::new(0x18));
        keys.set(0x800, KeyBlock::TwoK, StorageKey::new(0x20));
        assert_eq!(keys.get(0, KeyBlock::TwoK).bits(), 0x18);
        assert_eq!(keys.get(0xFFF, KeyBlock::TwoK).bits(), 0x20);
        assert_eq!(keys.get(0x1000, KeyBlock::TwoK).bits(), 0);
    }

    #[test]
    fn four_k_block_combines_two_keys() {
        let keys = StorageKeys::new(8192);
        keys.set(0x1000, KeyBlock::TwoK, StorageKey::new(0x14));
        keys.set(0x1800, KeyBlock::TwoK, StorageKey::new(0x2A));
        // The access-control bits come from the first block only.
        assert_eq!(keys.get(0x1FFF, KeyBlock::FourK).bits(), 0x1E);
        keys.set(0x1800, KeyBlock::FourK, StorageKey::new(0x30));
        assert_eq!(keys.get(0x1000, KeyBlock::TwoK).bits(), 0x30);
    }

    #[test]
    fn access_sets_reference_and_change() {
        let keys = StorageKeys::new(4096);
        keys.record_access(0, KeyBlock::FourK, false);
        assert_eq!(keys.get(0, KeyBlock::FourK).bits(), StorageKey::REFERENCE);
        keys.record_access(0, KeyBlock::FourK, true);
        keys.reset_bits(0, KeyBlock::FourK, StorageKey::REFERENCE);
        assert_eq!(keys.get(0, KeyBlock::FourK).bits(), StorageKey::CHANGE);
    }

    #[test]
    fn unused_bit_is_always_zero() {
        assert_eq!(StorageKey::new(0xFF).bits(), 0xFE);
        assert_eq!(StorageKey::new(0xFF).access_control(), 0xF0);
        assert!(StorageKey::new(0x08).is_fetch_protected());
    }
}
