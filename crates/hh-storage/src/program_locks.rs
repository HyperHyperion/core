// SPDX-License-Identifier: QPL-1.0

//! The locks of the `PERFORM LOCKED OPERATION` instruction.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The number of locks is two to this power.
const COUNT_BITS: u32 = 5;

/// One lock. Each lock has its own host cache line. Thus two CPUs that use different
/// locks do not make each other slow.
#[derive(Debug, Default)]
#[repr(align(64))]
struct Lock(Mutex<()>);

/// A group of locks that all CPUs share.
///
/// A program names a lock with a number, the program lock token. Different tokens can
/// select the same lock, because the number of locks is small.
#[derive(Debug, Default)]
pub struct ProgramLocks([Lock; 1 << COUNT_BITS]);

impl ProgramLocks {
    /// Waits for a lock, and holds it until the caller drops the result.
    ///
    /// - `token`: the program lock token.
    pub fn lock(&self, token: u64) -> MutexGuard<'_, ()> {
        let Lock(lock) = &self.0[Self::index(token)];
        // The lock protects no data, so a panic in a different thread has no effect.
        lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the number of the lock that a token selects.
    ///
    /// - `token`: the program lock token.
    fn index(token: u64) -> usize {
        // A token is usually an address, and many of them have equal low bits. The
        // multiplication moves the differences to the high bits.
        let hash = token.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (hash >> (u64::BITS - COUNT_BITS)) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_select_different_locks() {
        let used = |step: u64| {
            let indexes = (0..64).map(|number| ProgramLocks::index(number * step));
            indexes.collect::<std::collections::HashSet<_>>().len()
        };
        for step in [1, 8, 0x100, 0x1000] {
            assert!(used(step) > 16, "step {step:X}");
        }
    }
}
