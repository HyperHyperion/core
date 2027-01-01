// SPDX-License-Identifier: QPL-1.0

//! Expanded storage.
//!
//! This module is not a translation.

use crate::{Addressing, InvalidSize, MainStorage, PAGE_SIZE};

/// Guest expanded storage: blocks of 4096 bytes that programs can only copy to and from main
/// storage. Each block has a number. The blocks have no storage keys.
#[derive(Debug)]
pub struct ExpandedStorage(MainStorage);

/// The bytes of one block.
pub type ExpandedBlock = [u8; PAGE_SIZE as usize];

impl ExpandedStorage {
    /// Makes expanded storage that contains zeros.
    ///
    /// - `size`: the number of bytes. It must be a multiple of [`PAGE_SIZE`].
    pub fn new(size: u64) -> Result<Self, InvalidSize> {
        MainStorage::new(size).map(Self)
    }

    /// Returns the number of blocks.
    pub fn blocks(&self) -> u64 {
        self.0.size() / PAGE_SIZE
    }

    /// Returns the address of the first byte of a block.
    ///
    /// - `block`: the number of the block.
    fn address(&self, block: u64) -> Result<u64, Addressing> {
        let address = block.saturating_mul(PAGE_SIZE);
        if block < self.blocks() { Ok(address) } else { Err(Addressing { address }) }
    }

    /// Copies a block out of expanded storage.
    ///
    /// - `block`: the number of the block.
    /// - `into`: the buffer to fill.
    pub fn read(&self, block: u64, into: &mut ExpandedBlock) -> Result<(), Addressing> {
        self.0.read(self.address(block)?, into)
    }

    /// Copies a block into expanded storage.
    ///
    /// - `block`: the number of the block.
    /// - `from`: the bytes to copy.
    pub fn write(&self, block: u64, from: &ExpandedBlock) -> Result<(), Addressing> {
        self.0.write(self.address(block)?, from)
    }

    /// Sets all bytes to zero.
    pub fn clear(&self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_keeps_its_bytes() {
        let storage = ExpandedStorage::new(2 * PAGE_SIZE).unwrap();
        assert_eq!(storage.blocks(), 2);
        let mut bytes = [0; PAGE_SIZE as usize];
        storage.write(1, &[7; PAGE_SIZE as usize]).unwrap();
        storage.read(0, &mut bytes).unwrap();
        assert_eq!(bytes, [0; PAGE_SIZE as usize]);
        storage.read(1, &mut bytes).unwrap();
        assert_eq!(bytes, [7; PAGE_SIZE as usize]);
        storage.clear();
        storage.read(1, &mut bytes).unwrap();
        assert_eq!(bytes, [0; PAGE_SIZE as usize]);
    }

    #[test]
    fn other_blocks_are_not_available() {
        let storage = ExpandedStorage::new(PAGE_SIZE).unwrap();
        for block in [1, u64::MAX / PAGE_SIZE + 1, u64::MAX] {
            assert!(storage.read(block, &mut [0; PAGE_SIZE as usize]).is_err());
            assert!(storage.write(block, &[0; PAGE_SIZE as usize]).is_err());
        }
    }
}
