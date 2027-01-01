// SPDX-License-Identifier: QPL-1.0

//! Areas in which one CPU prepares changes to main storage.
//!
//! In a transaction, a CPU changes copies of pages. The address of a copy is a number that
//! no main storage contains, and [`MainStorage`] accepts it in the same operations. Thus
//! instructions do not have a separate path for such an operand.

use std::alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error};
use std::fmt;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::main_storage::{MainStorage, PAGE_SIZE};

/// The address of the first area.
const FIRST_ADDRESS: u64 = 1 << 63;
/// The maximum number of areas. A machine can have 128 CPUs.
const AREAS: usize = 128;

/// The host memory of one area. It exists from the first use to the end of the storage.
struct Memory(NonNull<u8>);

// SAFETY: `Memory` owns its allocation. All users change it only with atomic operations.
unsafe impl Send for Memory {}
// SAFETY: See `Send`.
unsafe impl Sync for Memory {}

impl Memory {
    /// The size and the alignment of the allocation.
    const LAYOUT: Layout = match Layout::from_size_align(PrivateArea::SIZE, PAGE_SIZE as usize) {
        Ok(layout) => layout,
        Err(_) => panic!("the size of an area is valid"),
    };

    /// Allocates the memory.
    fn new() -> Self {
        // SAFETY: The size is not zero.
        let memory = unsafe { alloc_zeroed(Self::LAYOUT) };
        Self(NonNull::new(memory).unwrap_or_else(|| handle_alloc_error(Self::LAYOUT)))
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: `new` made the allocation with the same layout.
        unsafe { dealloc(self.0.as_ptr(), Self::LAYOUT) };
    }
}

/// One area, and whether a CPU has it.
#[derive(Default)]
struct Slot {
    is_used: AtomicBool,
    memory: OnceLock<Memory>,
}

/// The areas that belong to one main storage.
pub(crate) struct PrivateAreas(Box<[Slot]>);

impl Default for PrivateAreas {
    fn default() -> Self {
        Self((0..AREAS).map(|_| Slot::default()).collect())
    }
}

impl PrivateAreas {
    /// Returns the host address of bytes in an area, or `None` if they are not in one area.
    ///
    /// - `address`: the address of the first byte.
    /// - `length`: the number of bytes.
    pub(crate) fn host(&self, address: u64, length: usize) -> Option<*mut u8> {
        let offset = usize::try_from(address.checked_sub(FIRST_ADDRESS)?).ok()?;
        let memory = self.0.get(offset / PrivateArea::SIZE)?.memory.get()?;
        let offset = offset % PrivateArea::SIZE;
        // SAFETY: The offset is in the allocation.
        (length <= PrivateArea::SIZE - offset).then(|| unsafe { memory.0.as_ptr().add(offset) })
    }
}

/// An area of [`PrivateArea::SIZE`] bytes that only one owner uses. Use its addresses with
/// the methods of the [`MainStorage`] that it came from.
///
/// The area contains any value at the start, and has no storage keys.
pub struct PrivateArea {
    storage: Arc<MainStorage>,
    index: usize,
}

impl PrivateArea {
    /// The number of bytes in an area.
    pub const SIZE: usize = 0x10_0000;

    /// Gets an area. It returns `None` if 128 owners have one.
    ///
    /// - `storage`: the main storage.
    pub fn new(storage: &Arc<MainStorage>) -> Option<Self> {
        let slots = &storage.private_areas().0;
        let index = slots.iter().position(|slot| !slot.is_used.swap(true, Ordering::Acquire))?;
        slots[index].memory.get_or_init(Memory::new);
        Some(Self { storage: Arc::clone(storage), index })
    }

    /// Returns the address of the first byte.
    pub fn address(&self) -> u64 {
        FIRST_ADDRESS + (self.index * Self::SIZE) as u64
    }
}

impl Drop for PrivateArea {
    fn drop(&mut self) {
        self.storage.private_areas().0[self.index].is_used.store(false, Ordering::Release);
    }
}

impl fmt::Debug for PrivateArea {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrivateArea").field("index", &self.index).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_has_its_own_bytes() {
        let storage = Arc::new(MainStorage::new(PAGE_SIZE).unwrap());
        let areas = [0, 1].map(|_| PrivateArea::new(&storage).unwrap());
        for (area, value) in areas.iter().zip([5u64, 6]) {
            storage.store(area.address() + 8, value).unwrap();
        }
        assert_eq!(areas.map(|area| storage.load(area.address() + 8)), [Ok(5u64), Ok(6)]);
        assert_eq!(storage.load::<u64>(8), Ok(0));
    }

    #[test]
    fn an_access_stays_in_its_area() {
        let storage = Arc::new(MainStorage::new(PAGE_SIZE).unwrap());
        let area = PrivateArea::new(&storage).unwrap();
        let end = area.address() + PrivateArea::SIZE as u64;
        assert!(storage.load::<u64>(end - 8).is_ok());
        assert!(storage.load::<u64>(end - 7).is_err());
        assert!(storage.load::<u64>(end).is_err());
        assert!(storage.load::<u64>(u64::MAX).is_err());
        assert!(storage.load::<u64>(FIRST_ADDRESS - 4).is_err());
    }

    #[test]
    fn a_dropped_area_is_available_again() {
        let storage = Arc::new(MainStorage::new(PAGE_SIZE).unwrap());
        let mut areas: Vec<_> = (0..AREAS).map(|_| PrivateArea::new(&storage).unwrap()).collect();
        assert!(PrivateArea::new(&storage).is_none());
        areas.pop();
        assert!(PrivateArea::new(&storage).is_some());
    }
}
