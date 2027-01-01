// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The queue of I/O interruptions.

use std::cmp::Reverse;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The name of a subchannel.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct SubchannelId {
    /// The subchannel set, 0 to 3.
    pub set: u8,
    /// The number in the set.
    pub number: u16,
}

impl SubchannelId {
    /// Returns the subsystem-identification word.
    pub fn word(self) -> u32 {
        0x0001_0000 | u32::from(self.set) << 17 | u32::from(self.number)
    }

    /// Makes the name from a subsystem-identification word. It returns `None` if the word is
    /// not valid.
    ///
    /// - `word`: the word.
    pub fn from_word(word: u32) -> Option<Self> {
        let is_valid = word & 0xFFF9_0000 == 0x0001_0000;
        is_valid.then_some(Self { set: (word >> 17 & 3) as u8, number: word as u16 })
    }
}

/// A subchannel that waits for a CPU.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waiting {
    pub(crate) id: SubchannelId,
    /// The interruption subclass, or the number of an S/370 channel. It is 0 to 31.
    pub(crate) class: u8,
    /// The priority in the class. A large number is first.
    pub(crate) priority: u8,
}

impl Waiting {
    /// Returns the bit for a class. Class 0 is the first bit.
    ///
    /// - `class`: the class.
    fn bit(class: u8) -> u32 {
        0x8000_0000 >> class
    }

    /// Returns the value that gives the sequence in the queue.
    fn rank(&self) -> (u8, Reverse<u8>) {
        (self.class, Reverse(self.priority))
    }
}

/// The subchannels with an interruption that no CPU accepted. Each subchannel is in the queue
/// one time at most.
#[derive(Debug, Default)]
pub(crate) struct Interruptions {
    waiting: Mutex<Vec<Waiting>>,
    /// One bit for each class that has a subchannel in the queue.
    classes: AtomicU32,
}

impl Interruptions {
    /// Returns the queue.
    fn lock(&self) -> MutexGuard<'_, Vec<Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Calculates the class bits again after a change of the queue.
    ///
    /// - `waiting`: the queue.
    fn publish(&self, waiting: &[Waiting]) {
        let classes = waiting.iter().fold(0, |bits, entry| bits | Waiting::bit(entry.class));
        self.classes.store(classes, Ordering::Release);
    }

    /// Adds a subchannel to the queue. It returns false if the subchannel is already in it.
    ///
    /// - `entry`: the subchannel.
    pub(crate) fn add(&self, entry: Waiting) -> bool {
        let mut waiting = self.lock();
        if waiting.iter().any(|other| other.id == entry.id) {
            return false;
        }
        let at = waiting.partition_point(|other| other.rank() <= entry.rank());
        waiting.insert(at, entry);
        self.publish(&waiting);
        true
    }

    /// Removes a subchannel from the queue.
    ///
    /// - `id`: the subchannel.
    pub(crate) fn remove(&self, id: SubchannelId) {
        let mut waiting = self.lock();
        waiting.retain(|entry| entry.id != id);
        self.publish(&waiting);
    }

    /// Returns one bit for each class that has an interruption. Class 0 is the first bit.
    pub(crate) fn classes(&self) -> u32 {
        self.classes.load(Ordering::Acquire)
    }

    /// Removes the first subchannel of the permitted classes from the queue, and returns it.
    ///
    /// - `mask`: one bit for each permitted class.
    /// - `set`: the permitted subchannel set, or `None` for all sets.
    pub(crate) fn take(&self, mask: u32, set: Option<u8>) -> Option<SubchannelId> {
        if self.classes() & mask == 0 {
            return None;
        }
        let mut waiting = self.lock();
        let at = waiting.iter().position(|entry| {
            Waiting::bit(entry.class) & mask != 0 && set.is_none_or(|set| set == entry.id.set)
        })?;
        let entry = waiting.remove(at);
        self.publish(&waiting);
        Some(entry.id)
    }
}
