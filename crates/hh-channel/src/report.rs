// SPDX-License-Identifier: QPL-1.0
// MACHCHK.C    (C) Copyright Jan Jaeger, 2000-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from machchk.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Channel reports. They tell the operating system that a device or a channel path changed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::interruption::SubchannelId;

/// The largest number of words in the queue.
const CAPACITY: usize = 4096;
/// The report is the result of an instruction of the program.
const SOLICITED: u32 = 0x4000_0000;
/// Some reports are lost.
const OVERFLOW: u32 = 0x2000_0000;
/// The next word is a part of the same report.
const CHAINED: u32 = 0x1000_0000;
/// The source is a subchannel.
const SUBCHANNEL: u32 = 0x0300_0000;
/// The source is a channel path.
const PATH: u32 = 0x0400_0000;
/// The report is about the state of the source, not about an error.
const ANCILLARY: u32 = 0x0080_0000;
/// The channel path is in its initial state.
const INITIALIZED: u32 = 0x0002_0000;
/// The device of the subchannel is different.
const CHANGED: u32 = 0x0004_0000;
/// The channel path is not available.
const NOT_AVAILABLE: u32 = 0x0007_0000;

/// The channel reports that the program did not read yet.
#[derive(Default)]
pub(crate) struct Reports {
    words: Mutex<VecDeque<u32>>,
    /// The CPUs must tell the program about new reports.
    is_new: AtomicBool,
}

impl Reports {
    /// Locks the queue.
    fn lock(&self) -> MutexGuard<'_, VecDeque<u32>> {
        self.words.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a report.
    ///
    /// - `report`: the words.
    fn add(&self, report: &[u32]) {
        let mut words = self.lock();
        if words.len() + report.len() > CAPACITY {
            if let Some(last) = words.back_mut() {
                *last |= OVERFLOW;
            }
        } else {
            words.extend(report);
        }
        self.is_new.store(true, Ordering::Release);
    }

    /// Tells that a subchannel has a different device, or none.
    ///
    /// - `id`: the subchannel.
    pub fn add_device(&self, id: SubchannelId) {
        const WORD: u32 = SUBCHANNEL | ANCILLARY | CHANGED;
        let number = WORD | u32::from(id.number);
        if id.set == 0 {
            self.add(&[number]);
        } else {
            self.add(&[number | CHAINED, WORD | u32::from(id.set) << 4]);
        }
    }

    /// Tells that the reset of a channel path ended.
    ///
    /// - `identifier`: the channel path.
    /// - `is_used`: a device uses the path.
    pub fn add_path(&self, identifier: u8, is_used: bool) {
        let state = if is_used { INITIALIZED } else { NOT_AVAILABLE };
        self.add(&[SOLICITED | PATH | ANCILLARY | state | u32::from(identifier)]);
    }

    /// Removes the next word from the queue.
    pub fn next(&self) -> Option<u32> {
        self.lock().pop_front()
    }

    /// Returns true if there are new reports.
    pub fn is_new(&self) -> bool {
        self.is_new.load(Ordering::Acquire)
    }

    /// Tells that the program knows about the reports. The result is false if a different CPU
    /// told the program first.
    pub fn accept(&self) -> bool {
        self.is_new.swap(false, Ordering::AcqRel)
    }

    /// Removes all reports.
    pub fn clear(&self) {
        self.lock().clear();
        self.is_new.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_its_source() {
        let reports = Reports::default();
        assert!(!reports.is_new());
        reports.add_device(SubchannelId { set: 0, number: 5 });
        reports.add_device(SubchannelId { set: 2, number: 6 });
        reports.add_path(7, true);
        reports.add_path(8, false);
        assert!(reports.accept());
        assert!(!reports.accept());
        let words: Vec<u32> = std::iter::from_fn(|| reports.next()).collect();
        assert_eq!(words, [0x0384_0005, 0x1384_0006, 0x0384_0020, 0x4482_0007, 0x4487_0008]);
    }

    #[test]
    fn a_full_queue_tells_that_reports_are_lost() {
        let reports = Reports::default();
        for _ in 0..=CAPACITY {
            reports.add_path(1, true);
        }
        let words: Vec<u32> = std::iter::from_fn(|| reports.next()).collect();
        assert_eq!((words.len(), words[0]), (CAPACITY, 0x4482_0001));
        assert_eq!(words[CAPACITY - 1], 0x6482_0001);
        reports.add_path(1, true);
        reports.clear();
        assert!(!reports.is_new() && reports.next().is_none());
    }
}
