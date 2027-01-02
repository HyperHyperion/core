// SPDX-License-Identifier: QPL-1.0
// CONFIG.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2023
// Translated to Rust from config.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The bytes of guest storage.
//!
//! # Concurrent access
//!
//! Guest CPUs and channels read and write the same bytes at the same time. Rust
//! permits this only for atomic operations. Thus this module uses them for all
//! accesses:
//!
//! - An aligned integer uses one atomic operation of its own width. The guest
//!   architecture makes such an access block-concurrent.
//! - An integer that is not aligned uses one atomic operation for each byte. The
//!   guest architecture does not make such an access block-concurrent.
//! - A block of bytes uses vector instructions. See the `block` module.
//!
//! Loads use `Acquire` order and stores use `Release` order. On x86-64 hosts
//! these are ordinary move instructions.
//!
//! The Rust memory model does not define a race between atomic operations of
//! different widths at the same address. A guest can cause such a race. The
//! supported hosts define the result, and it is the result that the guest
//! architecture permits.

use std::alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error};
use std::error::Error;
use std::fmt;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

use portable_atomic::AtomicU128;

use crate::block::{self, Block, Difference};
use crate::private::PrivateAreas;
use crate::{CpuGroup, ProgramLocks, StorageKeys};

/// The number of bytes in a page frame.
pub const PAGE_SIZE: u64 = 4096;

/// The access touches an absolute address that storage does not contain.
///
/// The CPU changes this error into an addressing exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addressing {
    /// The first absolute address of the access.
    pub address: u64,
}

impl fmt::Display for Addressing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no storage at absolute address {:X}", self.address)
    }
}

impl Error for Addressing {}

/// The size given for main storage is not a multiple of the page size, or is
/// zero, or is larger than the host can address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidSize {
    /// The size, in bytes.
    pub size: u64,
}

impl fmt::Display for InvalidSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes is not a valid main storage size", self.size)
    }
}

impl Error for InvalidSize {}

mod sealed {
    use super::{Addressing, MainStorage};

    /// The atomic operations for one integer type. Other crates cannot add types.
    pub trait Access: Sized {
        /// The number of bytes in the integer.
        const SIZE: usize;

        /// Returns the host address of an integer, if storage contains it.
        ///
        /// - `storage`: main storage.
        /// - `address`: the absolute address of the first byte.
        fn host(storage: &MainStorage, address: u64) -> Result<*mut u8, Addressing>;

        /// Loads a big-endian integer.
        ///
        /// - `source`: the host address of the first byte.
        ///
        /// # Safety
        ///
        /// `source` must point to `SIZE` bytes that stay allocated during the
        /// call, and that other threads change only with atomic operations.
        unsafe fn load(source: *mut u8) -> Self;

        /// Stores an integer in big-endian order.
        ///
        /// - `target`: the host address of the first byte.
        ///
        /// # Safety
        ///
        /// `target` has the same conditions as `source` in [`Access::load`].
        unsafe fn store(self, target: *mut u8);

        /// Replaces a big-endian integer if it is equal to an expected value, as
        /// one interlocked operation. It returns the integer before the change.
        ///
        /// - `target`: the host address of the first byte.
        /// - `expected`: the value that the integer must have.
        /// - `new`: the new value.
        ///
        /// # Safety
        ///
        /// `target` has the same conditions as `source` in [`Access::load`], and
        /// it must be aligned.
        unsafe fn compare_and_swap(target: *mut u8, expected: Self, new: Self) -> Self;
    }
}

use sealed::Access;

/// An unsigned integer that guest storage can hold: `u8`, `u16`, `u32`, `u64` or
/// `u128`.
///
/// Hosts without an atomic operation for 16 bytes use a lock for `u128`. On these
/// hosts, an access with a different type can occur during the operation. All x86-64
/// hosts since 2006 and all 64-bit Arm hosts have the operation.
pub trait StorageInt: Access + Copy {}

/// Implements [`StorageInt`] for an integer type and its atomic type.
macro_rules! storage_int {
    ($($int:ty => $atomic:ty),* $(,)?) => {$(
        impl StorageInt for $int {}

        impl Access for $int {
            const SIZE: usize = size_of::<$int>();

            #[inline(always)]
            fn host(storage: &MainStorage, address: u64) -> Result<*mut u8, Addressing> {
                storage.host_of::<{ size_of::<$int>() }>(address)
            }

            #[inline(always)]
            unsafe fn load(source: *mut u8) -> Self {
                let wide = source.cast::<$int>();
                if wide.is_aligned() {
                    // SAFETY: The caller guarantees the bytes, and the address is aligned.
                    return Self::from_be(unsafe { <$atomic>::from_ptr(wide) }.load(Ordering::Acquire));
                }
                let mut bytes = [0; size_of::<$int>()];
                for (offset, byte) in bytes.iter_mut().enumerate() {
                    // SAFETY: The caller guarantees the bytes, and a byte is always aligned.
                    *byte = unsafe { AtomicU8::from_ptr(source.add(offset)) }.load(Ordering::Acquire);
                }
                Self::from_be_bytes(bytes)
            }

            #[inline(always)]
            unsafe fn store(self, target: *mut u8) {
                let wide = target.cast::<$int>();
                if wide.is_aligned() {
                    // SAFETY: The caller guarantees the bytes, and the address is aligned.
                    unsafe { <$atomic>::from_ptr(wide) }.store(self.to_be(), Ordering::Release);
                    return;
                }
                for (offset, byte) in self.to_be_bytes().into_iter().enumerate() {
                    // SAFETY: The caller guarantees the bytes, and a byte is always aligned.
                    unsafe { AtomicU8::from_ptr(target.add(offset)) }.store(byte, Ordering::Release);
                }
            }

            #[inline(always)]
            unsafe fn compare_and_swap(target: *mut u8, expected: Self, new: Self) -> Self {
                // SAFETY: The caller guarantees the bytes and the alignment.
                let wide = unsafe { <$atomic>::from_ptr(target.cast::<$int>()) };
                let (expected, new) = (expected.to_be(), new.to_be());
                let old = wide.compare_exchange(expected, new, Ordering::SeqCst, Ordering::SeqCst);
                Self::from_be(old.unwrap_or_else(|old| old))
            }
        }
    )*};
}

storage_int!(
    u8 => AtomicU8, u16 => AtomicU16, u32 => AtomicU32, u64 => AtomicU64, u128 => AtomicU128,
);

/// Guest main storage, with its storage keys.
///
/// The methods also accept the addresses of a [`PrivateArea`](crate::PrivateArea). Thus, if a
/// guest can supply all 64 bits of an address, compare it with [`MainStorage::size`] first.
pub struct MainStorage {
    base: NonNull<u8>,
    layout: Layout,
    size: u64,
    keys: StorageKeys,
    locks: ProgramLocks,
    cpus: Arc<CpuGroup>,
    private: PrivateAreas,
}

// SAFETY: `MainStorage` owns its allocation, and changes it only with atomic operations.
unsafe impl Send for MainStorage {}
// SAFETY: See `Send`. No method gives a plain reference to the bytes.
unsafe impl Sync for MainStorage {}

impl MainStorage {
    /// Makes main storage that contains zeros, with all storage keys zero.
    ///
    /// - `size`: the number of bytes. It must be a multiple of [`PAGE_SIZE`].
    pub fn new(size: u64) -> Result<Self, InvalidSize> {
        let invalid = InvalidSize { size };
        if size == 0 || !size.is_multiple_of(PAGE_SIZE) {
            return Err(invalid);
        }
        let host_size = usize::try_from(size).map_err(|_| invalid)?;
        let layout = Layout::from_size_align(host_size, PAGE_SIZE as usize).map_err(|_| invalid)?;
        // SAFETY: The size is not zero.
        let base = unsafe { alloc_zeroed(layout) };
        let Some(base) = NonNull::new(base) else { handle_alloc_error(layout) };
        Ok(Self {
            base,
            layout,
            size,
            keys: StorageKeys::new(size),
            locks: ProgramLocks::default(),
            cpus: Arc::default(),
            private: PrivateAreas::default(),
        })
    }

    /// Returns the number of bytes in main storage.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Returns the storage keys.
    pub fn keys(&self) -> &StorageKeys {
        &self.keys
    }

    /// Returns the locks of `PERFORM LOCKED OPERATION`.
    pub fn program_locks(&self) -> &ProgramLocks {
        &self.locks
    }

    /// Returns the CPUs that use this storage.
    pub fn cpus(&self) -> &Arc<CpuGroup> {
        &self.cpus
    }

    /// Returns the areas in which CPUs prepare their changes.
    pub(crate) fn private_areas(&self) -> &PrivateAreas {
        &self.private
    }

    /// Returns the host address of bytes in a private area.
    ///
    /// - `address`: the address of the first byte.
    /// - `length`: the number of bytes.
    #[cold]
    fn private_host(&self, address: u64, length: usize) -> Result<*mut u8, Addressing> {
        self.private.host(address, length).ok_or(Addressing { address })
    }

    /// Returns the host address of a guest range, if storage or a private area contains
    /// all of it.
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `length`: the number of bytes.
    #[inline(always)]
    fn host(&self, address: u64, length: usize) -> Result<*mut u8, Addressing> {
        match address.checked_add(length as u64) {
            Some(end) if end <= self.size => {
                // SAFETY: The range is in the allocation, so the offset is too.
                Ok(unsafe { self.base.as_ptr().add(address as usize) })
            }
            _ => self.private_host(address, length),
        }
    }

    /// Does the function of [`MainStorage::host`] for an operand with a fixed size. It is
    /// faster, because storage contains one page or more.
    ///
    /// - `SIZE`: the number of bytes, not more than a page.
    /// - `address`: the absolute address of the first byte.
    #[inline(always)]
    fn host_of<const SIZE: usize>(&self, address: u64) -> Result<*mut u8, Addressing> {
        const { assert!(SIZE <= PAGE_SIZE as usize) };
        if address <= self.size - SIZE as u64 {
            // SAFETY: The range is in the allocation, so the offset is too.
            Ok(unsafe { self.base.as_ptr().add(address as usize) })
        } else {
            self.private_host(address, SIZE)
        }
    }

    /// Loads an integer. Guest storage is big-endian.
    ///
    /// - `address`: the absolute address of the first byte.
    #[inline(always)]
    pub fn load<T: StorageInt>(&self, address: u64) -> Result<T, Addressing> {
        let source = T::host(self, address)?;
        // SAFETY: `host` checked the range. All accesses to storage are atomic.
        Ok(unsafe { T::load(source) })
    }

    /// Loads the three halfwords at an even address into the high bytes of a number. The other
    /// two bytes of the number have no meaning.
    ///
    /// - `address`: the absolute address of the first byte.
    #[inline(always)]
    pub fn load_halfwords(&self, address: u64) -> Result<u64, Addressing> {
        let source = self.host_of::<6>(address)?;
        let offset = source.addr() % 8;
        assert!(offset % 2 == 0, "the address must be even");
        // One or two doublewords contain the bytes. Two loads are faster than a branch.
        // SAFETY: `host_of` checked the range, and the offset is even. The size of storage is a
        // multiple of 8, so that storage contains both doublewords. All accesses are atomic.
        let [first, last] = unsafe {
            [source.sub(offset), source.add(4).sub((offset + 4) % 8)]
                .map(|source| AtomicU64::from_ptr(source.cast()).load(Ordering::Acquire))
        };
        let both = u128::from(u64::from_be(first)) << 64 | u128::from(u64::from_be(last));
        Ok((both << (8 * offset) >> 64) as u64)
    }

    /// Stores an integer. Guest storage is big-endian.
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `value`: the integer to store.
    #[inline(always)]
    pub fn store<T: StorageInt>(&self, address: u64, value: T) -> Result<(), Addressing> {
        let target = T::host(self, address)?;
        // SAFETY: `host` checked the range. All accesses to storage are atomic.
        unsafe { value.store(target) };
        Ok(())
    }

    /// Loads consecutive integers. This is faster than one call for each of them, because it
    /// examines the address one time.
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `into`: the integers to fill.
    #[inline(always)]
    pub fn load_all<T: StorageInt>(&self, address: u64, into: &mut [T]) -> Result<(), Addressing> {
        let source = self.host(address, size_of_val(into))?;
        for (index, value) in into.iter_mut().enumerate() {
            // SAFETY: `host` checked the range. All accesses to storage are atomic.
            *value = unsafe { T::load(source.add(index * T::SIZE)) };
        }
        Ok(())
    }

    /// Stores consecutive integers. See [`MainStorage::load_all`].
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `from`: the integers.
    #[inline(always)]
    pub fn store_all<T: StorageInt>(
        &self,
        address: u64,
        from: impl ExactSizeIterator<Item = T>,
    ) -> Result<(), Addressing> {
        let count = from.len();
        let target = self.host(address, count * T::SIZE)?;
        for (index, value) in from.take(count).enumerate() {
            // SAFETY: `host` checked the range. All accesses to storage are atomic.
            unsafe { value.store(target.add(index * T::SIZE)) };
        }
        Ok(())
    }

    /// Replaces an integer if it is equal to an expected value, as one
    /// interlocked operation. It returns the integer before the change.
    ///
    /// - `address`: the absolute address of the first byte. It must be a multiple
    ///   of the size. Otherwise, the function panics.
    /// - `expected`: the value that the integer must have.
    /// - `new`: the new value.
    #[inline]
    pub fn compare_and_swap<T: StorageInt>(
        &self,
        address: u64,
        expected: T,
        new: T,
    ) -> Result<T, Addressing> {
        let target = self.host(address, T::SIZE)?;
        assert!(target.addr().is_multiple_of(T::SIZE), "the operand must be aligned");
        // SAFETY: `host` checked the range, and the line above the alignment. All
        // accesses to storage are atomic.
        Ok(unsafe { T::compare_and_swap(target, expected, new) })
    }

    /// Changes one byte as one interlocked operation, and returns the byte before
    /// the change.
    ///
    /// - `address`: the absolute address of the byte.
    /// - `change`: calculates the new byte from the old byte. It can run more
    ///   than once if other CPUs change the same byte.
    #[inline]
    pub fn update(&self, address: u64, change: impl Fn(u8) -> u8) -> Result<u8, Addressing> {
        let target = self.host(address, 1)?;
        // SAFETY: `host` checked the address, and a byte is always aligned.
        let byte = unsafe { AtomicU8::from_ptr(target) };
        let mut old = byte.load(Ordering::Acquire);
        loop {
            let new = change(old);
            match byte.compare_exchange_weak(old, new, Ordering::SeqCst, Ordering::Acquire) {
                Ok(_) => return Ok(old),
                Err(current) => old = current,
            }
        }
    }

    /// Copies bytes out of storage, with host vector instructions. If it returns an error, it copies nothing.
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `into`: the buffer to fill.
    pub fn read(&self, address: u64, into: &mut [u8]) -> Result<(), Addressing> {
        let source = self.host(address, into.len())?;
        // SAFETY: `host` checked the range. All accesses to storage are atomic. A
        // buffer with a unique reference cannot overlap guest storage.
        unsafe { block::load(Block { source, target: into.as_mut_ptr(), length: into.len() }) };
        Ok(())
    }

    /// Copies bytes into storage, with host vector instructions. If it returns an error, it copies nothing.
    ///
    /// - `address`: the absolute address of the first byte.
    /// - `from`: the bytes to copy.
    pub fn write(&self, address: u64, from: &[u8]) -> Result<(), Addressing> {
        let target = self.host(address, from.len())?;
        // SAFETY: See `read`.
        unsafe { block::store(Block { source: from.as_ptr(), target, length: from.len() }) };
        Ok(())
    }

    /// Copies bytes in storage, with host vector instructions. If it returns an error, it copies
    /// nothing. If the target starts in the source, the contents of the target have no meaning.
    ///
    /// - `target`, `source`: the absolute addresses of the first bytes.
    /// - `length`: the number of bytes.
    #[inline]
    pub fn copy(&self, target: u64, source: u64, length: usize) -> Result<(), Addressing> {
        let (target, source) = (self.host(target, length)?, self.host(source, length)?);
        // SAFETY: See `read`.
        unsafe { block::copy(Block { source, target, length }) };
        Ok(())
    }

    /// Compares bytes in storage, with host vector instructions. Returns the first difference.
    ///
    /// - `a`, `b`: the absolute addresses of the first bytes.
    /// - `length`: the number of bytes.
    #[inline]
    pub fn compare(&self, a: u64, b: u64, length: usize) -> Result<Option<Difference>, Addressing> {
        let blocks = [self.host(a, length)?, self.host(b, length)?];
        // SAFETY: See `read`.
        Ok(unsafe { block::compare(blocks, length) })
    }

    /// Sets all bytes and all storage keys to zero.
    pub fn clear(&self) {
        const ZEROS: [u8; PAGE_SIZE as usize] = [0; PAGE_SIZE as usize];
        for page in (0..self.size).step_by(ZEROS.len()) {
            self.write(page, &ZEROS).expect("the size is a multiple of the page size");
        }
        self.keys.clear();
    }
}

impl Drop for MainStorage {
    /// Releases the allocation.
    fn drop(&mut self) {
        // SAFETY: `new` made the allocation with the same layout.
        unsafe { dealloc(self.base.as_ptr(), self.layout) };
    }
}

impl fmt::Debug for MainStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MainStorage").field("size", &self.size).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes two pages of storage for a test.
    fn storage() -> MainStorage {
        MainStorage::new(2 * PAGE_SIZE).unwrap()
    }

    #[test]
    fn size_must_be_whole_pages() {
        for size in [0, 1, PAGE_SIZE + 8, u64::MAX - PAGE_SIZE + 1] {
            assert_eq!(MainStorage::new(size).unwrap_err(), InvalidSize { size });
        }
        assert_eq!(storage().size(), 8192);
    }

    #[test]
    fn compare_and_swap_returns_the_old_value() {
        let storage = storage();
        storage.store(8, 5u32).unwrap();
        assert_eq!(storage.compare_and_swap(8, 4u32, 6), Ok(5));
        assert_eq!(storage.compare_and_swap(8, 5u32, 6), Ok(5));
        assert_eq!(storage.load::<u32>(8), Ok(6));
        assert!(storage.compare_and_swap(storage.size(), 0u64, 1).is_err());
    }

    #[test]
    fn integers_are_big_endian_at_every_alignment() {
        let storage = storage();
        for address in 0..16 {
            storage.store(address, 0x0102_0304_0506_0708u64).unwrap();
            let mut bytes = [0; 8];
            storage.read(address, &mut bytes).unwrap();
            assert_eq!(bytes, [1, 2, 3, 4, 5, 6, 7, 8]);
            assert_eq!(storage.load::<u64>(address), Ok(0x0102_0304_0506_0708));
            assert_eq!(storage.load::<u32>(address + 1), Ok(0x0203_0405));
            assert_eq!(storage.load::<u16>(address + 3), Ok(0x0405));
            assert_eq!(storage.load::<u8>(address + 7), Ok(8));
        }
    }

    #[test]
    fn three_halfwords_can_be_in_two_doublewords() {
        let storage = storage();
        storage.write(0, &std::array::from_fn::<u8, 16, _>(|index| index as u8)).unwrap();
        for address in [0, 2, 4, 6, 8] {
            let bytes = storage.load_halfwords(address).unwrap().to_be_bytes();
            assert!((address as u8..).zip(&bytes[..6]).all(|(a, b)| a == *b), "{bytes:?}");
        }
        assert!(storage.load_halfwords(storage.size() - 6).is_ok());
        assert!(storage.load_halfwords(storage.size() - 4).is_err());
    }

    #[test]
    fn access_past_the_end_changes_nothing() {
        let storage = storage();
        let last = storage.size() - 4;
        let error = Err(Addressing { address: last });
        assert_eq!(storage.store(last, u64::MAX), error);
        assert_eq!(storage.write(last, &[0xFF; 5]), error);
        assert_eq!(storage.load::<u32>(last), Ok(0));
        assert!(storage.load::<u8>(storage.size()).is_err());
        assert!(storage.load::<u64>(u64::MAX - 3).is_err());
    }

    #[test]
    fn updates_from_many_threads_are_not_lost() {
        let storage = storage();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..1000 {
                        storage.update(3, |byte| byte.wrapping_add(1)).unwrap();
                    }
                });
            }
        });
        assert_eq!(storage.load::<u8>(3), Ok((4000 % 256) as u8));
        assert!(storage.update(storage.size(), |byte| byte).is_err());
    }

    #[test]
    fn clear_sets_bytes_and_keys_to_zero() {
        let storage = storage();
        storage.write(4090, &[0xFF; 12]).unwrap();
        storage.keys().set(0, crate::KeyBlock::FourK, crate::StorageKey::new(0xF6));
        storage.clear();
        let mut bytes = [1; 12];
        storage.read(4090, &mut bytes).unwrap();
        assert_eq!(bytes, [0; 12]);
        assert_eq!(storage.keys().get(0, crate::KeyBlock::FourK), crate::StorageKey::new(0));
    }

    #[test]
    fn aligned_integers_do_not_tear() {
        let storage = storage();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..50_000 {
                    storage.store(8, 0u64).unwrap();
                    storage.store(8, u64::MAX).unwrap();
                }
            });
            for _ in 0..50_000 {
                let value = storage.load::<u64>(8).unwrap();
                assert!(value == 0 || value == u64::MAX, "{value:X}");
            }
        });
    }
}
