// SPDX-License-Identifier: QPL-1.0
// TRANSACT.C   (C) Copyright "Fish" (David B. Trout), 2017-2021
//              (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2021-2023
// TRANSACT.H   (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2020-2021
// Translated to Rust from transact.c and transact.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The storage that a transaction reads and changes.
//!
//! The first access to a page gives the transaction a private copy of the page. The copy has
//! the same layout, so that an operand in it is as contiguous as in main storage. Each line
//! of 256 bytes is copied at its first access. The module keeps a second copy of the line.
//!
//! At the end, the second copies must be equal to main storage. Otherwise, a different CPU or
//! a channel changed a line, and the transaction cannot complete. If all of them are equal,
//! the changed lines go to main storage.

use std::sync::Arc;

use hh_storage::{MainStorage, PAGE_SIZE, PrivateArea};

use crate::access::Access;

/// The number of bytes in a line. This is the unit in which the CPU finds conflicts.
const LINE_SIZE: u64 = 256;
/// The maximum number of pages in a transaction.
const MAX_PAGES: usize = PrivateArea::SIZE / PAGE_SIZE as usize;

/// One page that the transaction accessed.
#[derive(Clone, Copy, Debug)]
struct Page {
    /// The absolute address of the page.
    absolute: u64,
    /// The logical address of the page at the first access.
    logical: u64,
    /// The lines that the transaction accessed. Line 0 is the low bit.
    accessed: u16,
    /// The lines that the transaction changed.
    changed: u16,
}

/// A line that a different CPU or a channel changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The logical address of the line.
    pub address: u64,
    /// The type of access that the transaction made.
    pub access: Access,
}

/// All pages that one transaction accessed.
#[derive(Debug)]
pub struct Footprint {
    /// The private copies of the pages, in the sequence of `pages`.
    area: Option<PrivateArea>,
    pages: Vec<Page>,
    /// The contents of each accessed line before the transaction.
    originals: Vec<[u8; PAGE_SIZE as usize]>,
    /// The probable index in `pages` for some bits of the page number. It makes the usual
    /// search fast.
    hints: [u8; 64],
}

impl Default for Footprint {
    fn default() -> Self {
        Self { area: None, pages: Vec::new(), originals: Vec::new(), hints: [0; 64] }
    }
}

/// Returns the numbers of the lines that are in a bit mask.
///
/// - `mask`: one bit for each line.
fn lines(mask: u16) -> impl Iterator<Item = u64> {
    (0..PAGE_SIZE / LINE_SIZE).filter(move |line| mask >> line & 1 != 0)
}

impl Footprint {
    /// Makes the footprint ready for a new transaction.
    pub fn clear(&mut self) {
        self.pages.clear();
    }

    /// Returns the index of a page in the list.
    ///
    /// - `absolute`: the absolute address of the page.
    #[inline]
    fn find(&mut self, absolute: u64) -> Option<usize> {
        let hint = &mut self.hints[(absolute / PAGE_SIZE) as usize % 64];
        let is_page = |page: &Page| page.absolute == absolute;
        if self.pages.get(usize::from(*hint)).is_some_and(is_page) {
            return Some((*hint).into());
        }
        let index = self.pages.iter().position(is_page)?;
        *hint = index as u8;
        Some(index)
    }

    /// Adds a page to the list, and returns its index. It returns `None` if the list is full.
    ///
    /// - `storage`: main storage.
    /// - `absolute`: the absolute address of the page.
    /// - `logical`: the logical address of the page.
    #[cold]
    fn add(&mut self, storage: &Arc<MainStorage>, absolute: u64, logical: u64) -> Option<usize> {
        if self.area.is_none() {
            self.area = Some(PrivateArea::new(storage)?);
        }
        let index = self.pages.len();
        if index == MAX_PAGES {
            return None;
        }
        self.pages.push(Page { absolute, logical, accessed: 0, changed: 0 });
        if index == self.originals.len() {
            self.originals.push([0; PAGE_SIZE as usize]);
        }
        Some(index)
    }

    /// Returns the address of the private copy of a page.
    ///
    /// - `index`: the index of the page.
    fn copy(&self, index: usize) -> u64 {
        let area = self.area.as_ref().expect("the first page gets the area");
        area.address() + index as u64 * PAGE_SIZE
    }

    /// Returns the address of an operand in the private copy. It returns `None` if the
    /// transaction accesses too many pages.
    ///
    /// - `storage`: main storage.
    /// - `absolute`: the absolute address of the operand.
    /// - `logical`: the logical address of the operand.
    /// - `length`: the number of bytes, 1 or more. The function ignores bytes after the end
    ///   of the page.
    /// - `access`: the type of access.
    pub fn access(
        &mut self,
        storage: &Arc<MainStorage>,
        absolute: u64,
        logical: u64,
        length: u64,
        access: Access,
    ) -> Option<u64> {
        let offset = absolute % PAGE_SIZE;
        let block = absolute - offset;
        let index = match self.find(block) {
            Some(index) => index,
            None => self.add(storage, block, logical & !(PAGE_SIZE - 1))?,
        };
        let last = (offset + length).min(PAGE_SIZE) - 1;
        // All bits from the first line to the last line.
        let mask = u16::MAX << (offset / LINE_SIZE) & u16::MAX >> (15 - last / LINE_SIZE);
        let copy = self.copy(index);
        let page = &mut self.pages[index];
        let new = mask & !page.accessed;
        if new != 0 {
            page.accessed |= mask;
            for line in lines(new) {
                let start = line * LINE_SIZE;
                let original = &mut self.originals[index][start as usize..][..LINE_SIZE as usize];
                storage.read(block + start, original).expect("the CPU examined the address");
                storage.write(copy + start, original).expect("the area contains all pages");
            }
        }
        if access == Access::Store {
            page.changed |= mask;
        }
        Some(copy + offset)
    }

    /// Returns the address from which this CPU must fetch a part of an instruction. It is in
    /// the private copy if the transaction accessed that line. The fetch does not become a
    /// part of the transaction.
    ///
    /// - `absolute`: the absolute address.
    pub fn view(&mut self, absolute: u64) -> u64 {
        let offset = absolute % PAGE_SIZE;
        match self.find(absolute - offset) {
            Some(index) if self.pages[index].accessed >> (offset / LINE_SIZE) & 1 != 0 => {
                self.copy(index) + offset
            }
            _ => absolute,
        }
    }

    /// Returns a line that is not the same in main storage as at its first access.
    ///
    /// - `storage`: main storage.
    pub fn conflict(&self, storage: &MainStorage) -> Option<Conflict> {
        self.pages.iter().zip(&self.originals).find_map(|(page, original)| {
            lines(page.accessed).find_map(|line| {
                let start = line * LINE_SIZE;
                let mut current = [0; LINE_SIZE as usize];
                storage.read(page.absolute + start, &mut current).ok()?;
                let is_same = original[start as usize..][..LINE_SIZE as usize] == current;
                (!is_same).then(|| Conflict {
                    address: page.logical + start,
                    access: if page.changed >> line & 1 != 0 {
                        Access::Store
                    } else {
                        Access::Fetch
                    },
                })
            })
        })
    }

    /// Returns true if the transaction changed storage.
    pub fn has_changes(&self) -> bool {
        self.pages.iter().any(|page| page.changed != 0)
    }

    /// Writes the changed lines to main storage.
    ///
    /// - `storage`: main storage.
    pub fn commit(&self, storage: &MainStorage) {
        for (index, page) in self.pages.iter().enumerate() {
            for line in lines(page.changed) {
                let start = line * LINE_SIZE;
                let mut bytes = [0; LINE_SIZE as usize];
                storage
                    .read(self.copy(index) + start, &mut bytes)
                    .and_then(|()| storage.write(page.absolute + start, &bytes))
                    .expect("the first access examined the addresses");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes storage in which byte N of each page contains N modulo 256.
    fn storage() -> Arc<MainStorage> {
        let storage = Arc::new(MainStorage::new(300 * PAGE_SIZE).unwrap());
        for address in 0..4 * PAGE_SIZE {
            storage.store(address, address as u8).unwrap();
        }
        storage
    }

    #[test]
    fn changes_are_private_until_the_commit() {
        let storage = storage();
        let mut footprint = Footprint::default();
        let mut store = |absolute, value: u32| {
            let at = footprint.access(&storage, absolute, absolute, 4, Access::Store).unwrap();
            storage.store(at, value).unwrap();
        };
        // The second operand is in two lines.
        store(0x1004, 0xAABB_CCDD);
        store(0x20FE, 0x1122_3344);
        assert_eq!(storage.load::<u32>(0x1004), Ok(0x0405_0607));
        let at = footprint.access(&storage, 0x1006, 0x1006, 4, Access::Fetch).unwrap();
        assert_eq!(storage.load::<u32>(at), Ok(0xCCDD_0809));
        assert_eq!(footprint.conflict(&storage), None);
        footprint.commit(&storage);
        assert_eq!(storage.load::<u32>(0x1004), Ok(0xAABB_CCDD));
        assert_eq!(storage.load::<u32>(0x20FE), Ok(0x1122_3344));
        assert_eq!(storage.load::<u32>(0x2102), Ok(0x0203_0405));
    }

    #[test]
    fn a_change_by_a_different_cpu_is_a_conflict() {
        let storage = storage();
        let mut footprint = Footprint::default();
        footprint.access(&storage, 0x1010, 0x5010, 8, Access::Fetch).unwrap();
        footprint.access(&storage, 0x1210, 0x5210, 8, Access::Store).unwrap();
        // The transaction did not access this line.
        storage.store(0x1100, 1u8).unwrap();
        assert_eq!(footprint.conflict(&storage), None);
        storage.store(0x12FF, 1u8).unwrap();
        let conflict = Conflict { address: 0x5200, access: Access::Store };
        assert_eq!(footprint.conflict(&storage), Some(conflict));
        storage.store(0x1000, 1u8).unwrap();
        let conflict = Conflict { address: 0x5000, access: Access::Fetch };
        assert_eq!(footprint.conflict(&storage), Some(conflict));
        footprint.clear();
        assert_eq!(footprint.conflict(&storage), None);
    }

    #[test]
    fn instructions_come_from_the_changed_lines_only() {
        let storage = storage();
        let mut footprint = Footprint::default();
        assert_eq!(footprint.view(0x1002), 0x1002);
        let at = footprint.access(&storage, 0x1000, 0x1000, 2, Access::Store).unwrap();
        assert_eq!(footprint.view(0x1002), at + 2);
        assert_eq!(footprint.view(0x1100), 0x1100);
    }

    #[test]
    fn the_number_of_pages_has_a_limit() {
        let storage = storage();
        let mut footprint = Footprint::default();
        let mut pages = (0..300).map(|page| page * PAGE_SIZE);
        let mut access = |at| footprint.access(&storage, at, at, 1, Access::Fetch);
        assert!(pages.by_ref().take(MAX_PAGES).all(|page| access(page).is_some()));
        assert_eq!(access(pages.next().unwrap()), None);
        // The transaction can continue to use the pages that it has.
        assert!(access(0).is_some());
    }
}
