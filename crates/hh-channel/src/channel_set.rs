// SPDX-License-Identifier: QPL-1.0
// IO.C         (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from io.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The channel sets of S/370.
//!
//! Each S/370 CPU uses only the channels of one channel set. A program can connect a CPU to a
//! different set, for example after an error of a CPU.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The number of channel sets. Each subchannel set is one channel set.
const COUNT: u8 = 4;

/// The address of the CPU that uses each channel set.
#[derive(Debug)]
pub struct ChannelSets(Mutex<[Option<u16>; COUNT as usize]>);

impl Default for ChannelSets {
    /// Connects each CPU to the channel set with the same number.
    fn default() -> Self {
        Self(Mutex::new(Self::INITIAL))
    }
}

impl ChannelSets {
    const INITIAL: [Option<u16>; COUNT as usize] = [Some(0), Some(1), Some(2), Some(3)];

    /// Returns the address of the CPU for each set.
    fn lock(&self) -> MutexGuard<'_, [Option<u16>; COUNT as usize]> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns true if a channel set exists.
    ///
    /// - `set`: the channel set.
    pub fn exists(&self, set: u16) -> bool {
        set < COUNT.into()
    }

    /// Returns the channel set that a CPU uses.
    ///
    /// - `cpu`: the address of the CPU.
    pub fn of(&self, cpu: u16) -> Option<u8> {
        (0..COUNT).zip(*self.lock()).find(|(_, user)| *user == Some(cpu)).map(|(set, _)| set)
    }

    /// Returns the address of the CPU that uses a channel set.
    ///
    /// - `set`: the channel set.
    pub fn user(&self, set: u16) -> Option<u16> {
        self.lock().get(usize::from(set)).copied().flatten()
    }

    /// Connects a CPU to a channel set. Before this, the function disconnects the CPU from its
    /// old set. It returns false if a different CPU uses the set.
    ///
    /// - `cpu`: the address of the CPU.
    /// - `set`: the channel set.
    pub fn connect(&self, cpu: u16, set: u16) -> bool {
        let mut users = self.lock();
        for user in users.iter_mut().filter(|user| **user == Some(cpu)) {
            *user = None;
        }
        match users.get_mut(usize::from(set)) {
            Some(user @ None) => {
                *user = Some(cpu);
                true
            }
            _ => false,
        }
    }

    /// Disconnects a channel set from its CPU.
    ///
    /// - `set`: the channel set.
    pub fn disconnect(&self, set: u16) {
        if let Some(user) = self.lock().get_mut(usize::from(set)) {
            *user = None;
        }
    }

    /// Connects each CPU to the channel set with the same number.
    pub(crate) fn reset(&self) {
        *self.lock() = Self::INITIAL;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_uses_one_set_and_a_set_has_one_cpu() {
        let sets = ChannelSets::default();
        assert_eq!((sets.of(1), sets.of(4)), (Some(1), None));
        // A CPU that tries to connect to a set in use loses its old set.
        assert!(!sets.connect(1, 0));
        assert_eq!((sets.of(1), sets.user(1)), (None, None));
        sets.disconnect(0);
        assert!(sets.connect(1, 0));
        assert_eq!((sets.of(0), sets.user(0)), (None, Some(1)));
        assert!(!sets.exists(4));
        sets.reset();
        assert_eq!(sets.of(0), Some(0));
    }
}
