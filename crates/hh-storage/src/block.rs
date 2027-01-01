// SPDX-License-Identifier: QPL-1.0

//! Copies blocks of guest storage with host vector instructions.
//!
//! Other CPUs and channels can change guest storage during a copy. Rust does not
//! permit a plain vector access to such bytes, because that is a data race. There
//! is no atomic vector type. Thus the x86-64 version uses vector instructions in
//! inline assembly, which the Rust memory model permits. Other hosts use atomic
//! integers.
//!
//! All versions obey these rules:
//!
//! - They read each byte of the source one time, and write each byte of the target
//!   one time. Thus a copy cannot undo a store by a different CPU.
//! - An aligned word or doubleword is one access. `LOAD MULTIPLE` needs this.

/// The place of a block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    /// The host address of the first byte to read.
    pub source: *const u8,
    /// The host address of the first byte to write.
    pub target: *mut u8,
    /// The number of bytes.
    pub length: usize,
}

#[cfg(not(target_arch = "x86_64"))]
pub(crate) use portable::{load, store};
#[cfg(target_arch = "x86_64")]
pub(crate) use x86_64::{copy as load, copy as store};

#[cfg(target_arch = "x86_64")]
mod x86_64 {
    use std::arch::asm;

    use super::Block;

    /// The length from which `REP MOVSB` is faster than a loop.
    const LONG: usize = 1024;

    /// Copies one part of a block with one load and one store.
    ///
    /// - `$load`, `$store`: the instructions.
    /// - `$register`: the register that holds the part.
    /// - `$clobber`: the name of this register for the compiler.
    /// - `$block`: the block.
    /// - `$offset`: the offset of the part. The macro adds the size to it.
    /// - `$size`: the number of bytes in the part.
    macro_rules! copy_part {
        ($load:literal, $store:literal, $register:literal, $clobber:tt,
         $block:ident, $offset:ident, $size:literal) => {
            // SAFETY: The caller of the function guarantees the bytes at both
            // addresses. Inline assembly can access bytes that other threads change.
            unsafe {
                asm!(
                    concat!($load, " ", $register, ", [{source}]"),
                    concat!($store, " [{target}], ", $register),
                    source = in(reg) $block.source.add($offset),
                    target = in(reg) $block.target.add($offset),
                    out($clobber) _,
                    options(nostack, preserves_flags),
                );
            }
            $offset += $size;
        };
    }

    /// Copies a block.
    ///
    /// - `block`: the block.
    ///
    /// # Safety
    ///
    /// Both addresses must have `length` valid bytes, and the two areas must not
    /// overlap. All other accesses to guest storage must be atomic.
    #[inline]
    pub(crate) unsafe fn copy(block: Block) {
        if block.length >= LONG {
            // SAFETY: The caller guarantees the bytes. The direction flag is zero at
            // the start of inline assembly.
            unsafe {
                asm!(
                    "rep movsb",
                    inout("rsi") block.source => _,
                    inout("rdi") block.target => _,
                    inout("rcx") block.length => _,
                    options(nostack, preserves_flags),
                );
            }
            return;
        }
        // SAFETY: The caller guarantees the conditions.
        let mut offset = if block.length >= 32 { unsafe { copy_wide(block) } } else { 0 };
        while block.length - offset >= 16 {
            copy_part!("movdqu", "movdqu", "xmm0", "xmm0", block, offset, 16);
        }
        // The low bits of the length select the parts that remain.
        if block.length & 8 != 0 {
            copy_part!("mov", "mov", "rax", "rax", block, offset, 8);
        }
        if block.length & 4 != 0 {
            copy_part!("mov", "mov", "eax", "eax", block, offset, 4);
        }
        if block.length & 2 != 0 {
            copy_part!("mov", "mov", "ax", "ax", block, offset, 2);
        }
        if block.length & 1 != 0 {
            copy_part!("mov", "mov", "al", "al", block, offset, 1);
        }
        debug_assert_eq!(offset, block.length);
    }

    /// Copies the parts of 32 bytes, if the host has AVX. It returns the number of
    /// bytes that it copied.
    ///
    /// - `block`: the block.
    ///
    /// # Safety
    ///
    /// The conditions are the same as for [`copy`].
    #[inline]
    unsafe fn copy_wide(block: Block) -> usize {
        let mut offset = 0;
        if is_x86_feature_detected!("avx") {
            while block.length - offset >= 32 {
                copy_part!("vmovdqu", "vmovdqu", "ymm0", "xmm0", block, offset, 32);
            }
            // SAFETY: The host has AVX. The instruction clears the high halves of the
            // registers, so that the next SSE instructions are not slow. The compiler
            // knows from the ABI that it must not keep values in them.
            unsafe { asm!("vzeroupper", clobber_abi("C"), options(nostack, nomem)) };
        }
        offset
    }
}

/// The version for hosts that have no vector version. The tests also run it on
/// x86-64 hosts.
#[cfg(any(test, not(target_arch = "x86_64")))]
mod portable {
    use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

    use super::Block;

    /// Calls a macro for each part of a block. Each part is an aligned integer in
    /// guest storage.
    ///
    /// - `$guest`: the host address of the block in guest storage.
    /// - `$length`: the number of bytes.
    /// - `$access`: the macro. Its parameters are the integer type, the atomic type
    ///   and the offset of the part.
    macro_rules! for_each_part {
        ($guest:expr, $length:expr, $access:ident) => {
            let (start, length) = ($guest.addr(), $length);
            let mut offset = 0;
            while offset < length {
                let (address, remaining) = (start + offset, length - offset);
                if address.is_multiple_of(8) && remaining >= 8 {
                    $access!(u64, AtomicU64, offset);
                    offset += 8;
                } else if address.is_multiple_of(4) && remaining >= 4 {
                    $access!(u32, AtomicU32, offset);
                    offset += 4;
                } else {
                    $access!(u8, AtomicU8, offset);
                    offset += 1;
                }
            }
        };
    }

    /// Copies a block from guest storage to a buffer.
    ///
    /// - `block`: the block.
    ///
    /// # Safety
    ///
    /// Both addresses must have `length` valid bytes. All other accesses to guest
    /// storage must be atomic. No other thread can access the buffer.
    pub(crate) unsafe fn load(block: Block) {
        macro_rules! access {
            ($int:ty, $atomic:ty, $offset:ident) => {
                // SAFETY: The caller guarantees the bytes, and the macro aligns the
                // guest address. The buffer has no alignment.
                unsafe {
                    let source = block.source.add($offset).cast_mut().cast::<$int>();
                    let value = <$atomic>::from_ptr(source).load(Ordering::Acquire);
                    block.target.add($offset).cast::<$int>().write_unaligned(value);
                }
            };
        }
        for_each_part!(block.source, block.length, access);
    }

    /// Copies a block from a buffer to guest storage.
    ///
    /// - `block`: the block.
    ///
    /// # Safety
    ///
    /// The conditions are the same as for [`load`].
    pub(crate) unsafe fn store(block: Block) {
        macro_rules! access {
            ($int:ty, $atomic:ty, $offset:ident) => {
                // SAFETY: See `load`.
                unsafe {
                    let value = block.source.add($offset).cast::<$int>().read_unaligned();
                    let target = block.target.add($offset).cast::<$int>();
                    <$atomic>::from_ptr(target).store(value, Ordering::Release);
                }
            };
        }
        for_each_part!(block.target, block.length, access);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function that copies a block.
    type CopyBlock = unsafe fn(Block);

    #[test]
    fn every_version_copies_each_length_and_alignment() {
        let source: Vec<u8> = (0..2100u32).map(|number| (number % 251) as u8).collect();
        let versions: [CopyBlock; 4] = [load, store, portable::load, portable::store];
        for copy in versions {
            for length in (0..=300).chain([1023, 1024, 1025, 2048]) {
                for (from, to) in [(0, 0), (1, 0), (0, 3), (5, 7)] {
                    let mut target = vec![0xFF; 2100];
                    let block = Block {
                        source: source[from..][..length].as_ptr(),
                        target: target[to..][..length].as_mut_ptr(),
                        length,
                    };
                    // SAFETY: The slices contain the bytes, and do not overlap.
                    unsafe { copy(block) };
                    assert_eq!(target[to..][..length], source[from..][..length]);
                    assert!(target[..to].iter().chain(&target[to + length..]).all(|&b| b == 0xFF));
                }
            }
        }
    }
}
