// SPDX-License-Identifier: QPL-1.0
// CLOCK.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from clock.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The time-of-day clock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The number of seconds from the start of 1900, the epoch of the TOD clock, to
/// the start of 1970, the epoch of the host clock.
const SECONDS_TO_1970: u64 = 2_208_988_800;

/// The time-of-day (TOD) clock that all CPUs of a machine share.
///
/// Bit 51 of the clock is one microsecond. Thus one TOD unit is 1/4096 of a
/// microsecond. The clock starts again from zero after approximately 142 years.
#[derive(Debug)]
pub struct Clock {
    start: Instant,
    /// The TOD value at `start`.
    offset: AtomicU64,
    /// The last value that [`Clock::unique`] returned.
    last: AtomicU64,
}

impl Default for Clock {
    /// Makes a clock that shows the time of the host, in UTC.
    fn default() -> Self {
        // A host clock before 1970 is not correct. The guest can set the time.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let offset = Self::units(now + Duration::from_secs(SECONDS_TO_1970));
        Self { start: Instant::now(), offset: AtomicU64::new(offset), last: AtomicU64::new(0) }
    }
}

impl Clock {
    /// Changes a duration into TOD units. It ignores the bits that do not fit.
    ///
    /// - `duration`: the duration.
    pub const fn units(duration: Duration) -> u64 {
        (duration.as_nanos() * 4096 / 1000) as u64
    }

    /// Changes TOD units into a duration.
    ///
    /// - `units`: the number of TOD units.
    pub const fn duration(units: u64) -> Duration {
        Duration::from_nanos((units as u128 * 1000 / 4096) as u64)
    }

    /// Returns the TOD units since the machine started. A change of the clock does
    /// not change this value. Thus the CPU timer can use it.
    #[inline]
    pub fn elapsed(&self) -> u64 {
        Self::units(self.start.elapsed())
    }

    /// Returns the time of day.
    #[inline]
    pub fn now(&self) -> u64 {
        self.elapsed().wrapping_add(self.offset.load(Ordering::Relaxed))
    }

    /// Returns the time of day for a program that stores it. Two calls never return
    /// the same value, and a later call returns a larger value. Only
    /// [`Clock::set`] can move the clock back.
    pub fn unique(&self) -> u64 {
        let now = self.now();
        let last = self.last.try_update(Ordering::AcqRel, Ordering::Acquire, |last| {
            Some(now.max(last.wrapping_add(1)))
        });
        // `try_update` returns the value before the change.
        now.max(last.unwrap_or_else(|last| last).wrapping_add(1))
    }

    /// Changes the time of day.
    ///
    /// - `value`: the new time.
    pub fn set(&self, value: u64) {
        self.offset.store(value.wrapping_sub(self.elapsed()), Ordering::Release);
        self.last.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_microsecond_is_4096_units() {
        assert_eq!(Clock::units(Duration::from_micros(3)), 3 << 12);
        assert_eq!(Clock::duration(3 << 12), Duration::from_micros(3));
    }

    #[test]
    fn stored_values_are_unique() {
        let clock = Clock::default();
        // The high bit is one from 1971 to 2042.
        let mut last = clock.unique();
        assert!(last >> 63 == 1);
        for _ in 0..1000 {
            let next = clock.unique();
            assert!(next > last);
            last = next;
        }
    }

    #[test]
    fn a_program_can_set_the_clock_back() {
        let clock = Clock::default();
        clock.unique();
        clock.set(1000);
        let limit = 1000 + Clock::units(Duration::from_secs(60));
        assert!((1000..limit).contains(&clock.now()));
        assert!((1000..limit).contains(&clock.unique()));
    }
}
