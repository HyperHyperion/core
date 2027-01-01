// SPDX-License-Identifier: QPL-1.0
// CLOCK.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from clock.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The time-of-day clock.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::steering::{Episode, Steering};

/// The number of seconds from the start of 1900, the epoch of the TOD clock, to
/// the start of 1970, the epoch of the host clock.
const SECONDS_TO_1970: u64 = 2_208_988_800;

/// The time-of-day (TOD) clock that all CPUs of a machine share.
///
/// Bit 51 of the clock is one microsecond. Thus one TOD unit is 1/4096 of a
/// microsecond. The clock starts again from zero after approximately 142 years.
///
/// The physical clock shows the time of the host, and a program cannot change it. The TOD
/// clock is the sum of the physical clock, the TOD offset of the steering, and the TOD
/// epoch difference.
#[derive(Debug)]
pub struct Clock {
    start: Instant,
    /// The time of the physical clock at `start`.
    epoch: u64,
    /// The TOD value at `start`. It is valid only if `is_steered` is false.
    offset: AtomicU64,
    /// The steering rate is not zero. Thus the offset changes with the time.
    is_steered: AtomicBool,
    steering: Mutex<Steering>,
    /// The last value that [`Clock::unique`] returned.
    last: AtomicU64,
}

/// The parts of the clock at one time.
#[derive(Clone, Copy, Debug)]
pub struct ClockState {
    /// The time of the physical clock.
    pub physical: u64,
    /// The TOD offset, which is the result of the steering.
    pub offset: i64,
    /// The difference between the time-of-day clock and the physical clock.
    pub logical_offset: i64,
    /// The data that gives the offsets.
    pub steering: Steering,
}

impl Default for Clock {
    /// Makes a clock that shows the time of the host, in UTC.
    fn default() -> Self {
        // A host clock before 1970 is not correct. The guest can set the time.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let offset = Self::units(now + Duration::from_secs(SECONDS_TO_1970));
        Self {
            start: Instant::now(),
            epoch: offset,
            offset: AtomicU64::new(offset),
            is_steered: AtomicBool::new(false),
            steering: Mutex::default(),
            last: AtomicU64::new(0),
        }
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
        if self.is_steered.load(Ordering::Relaxed) {
            return self.steered();
        }
        self.elapsed().wrapping_add(self.offset.load(Ordering::Relaxed))
    }

    /// Returns the time of day when the steering rate is not zero.
    #[cold]
    fn steered(&self) -> u64 {
        let state = self.state();
        state.physical.wrapping_add_signed(state.logical_offset)
    }

    /// Returns the time of the physical clock.
    pub fn physical(&self) -> u64 {
        self.epoch.wrapping_add(self.elapsed())
    }

    /// Returns all parts of the clock at the current time.
    pub fn state(&self) -> ClockState {
        let steering = *self.steering.lock().unwrap_or_else(PoisonError::into_inner);
        let physical = self.physical();
        ClockState {
            physical,
            offset: steering.new.offset(physical),
            logical_offset: steering.logical_offset(physical),
            steering,
        }
    }

    /// Returns the time of day for a program that stores it. Two calls never return
    /// the same value, and a later call returns a larger value. Only the functions that
    /// change the time can move the clock back.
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
        self.change_time(|steering, physical| {
            let offset = value.wrapping_sub(physical) as i64;
            steering.difference = offset.wrapping_sub(steering.new.offset(physical));
        });
    }

    /// Changes the TOD epoch difference. The time of day changes immediately.
    ///
    /// - `difference`: the new difference, in TOD units.
    pub fn set_difference(&self, difference: i64) {
        self.change_time(|steering, _| steering.difference = difference);
    }

    /// Adds a value to the TOD offset. The time of day changes immediately.
    ///
    /// - `adjustment`: the value, in TOD units.
    pub fn adjust_offset(&self, adjustment: i64) {
        self.change_time(|steering, physical| {
            steering.start_episode(physical, |episode| {
                episode.base = episode.base.wrapping_add(adjustment);
            });
        });
    }

    /// Changes the steering rates. The time of day does not change, but the clock becomes
    /// faster or slower.
    ///
    /// - `change`: changes the rates of the new episode.
    pub fn steer(&self, change: impl FnOnce(&mut Episode)) {
        self.change_steering(|steering, physical| steering.start_episode(physical, change));
    }

    /// Changes the time of day. The next value of [`Clock::unique`] can be less than the
    /// last one.
    ///
    /// - `change`: see [`Clock::change_steering`].
    fn change_time(&self, change: impl FnOnce(&mut Steering, u64)) {
        self.change_steering(change);
        self.last.store(0, Ordering::Release);
    }

    /// Changes the steering data, and then the values that [`Clock::now`] uses.
    ///
    /// - `change`: the change. Its second parameter is the time of the physical clock.
    fn change_steering(&self, change: impl FnOnce(&mut Steering, u64)) {
        let mut steering = self.steering.lock().unwrap_or_else(PoisonError::into_inner);
        let physical = self.physical();
        change(&mut steering, physical);
        let offset = self.epoch.wrapping_add_signed(steering.logical_offset(physical));
        self.offset.store(offset, Ordering::Release);
        self.is_steered.store(steering.new.rate() != 0, Ordering::Release);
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

    #[test]
    fn steering_changes_the_speed_but_not_the_time() {
        let clock = Clock::default();
        // The largest rate is 122 microseconds in one second.
        clock.steer(|episode| episode.gross_rate = i32::MIN);
        let before = clock.unique();
        std::thread::sleep(Duration::from_millis(5));
        assert!(clock.unique() > before);
        let state = clock.state();
        let microsecond = Clock::units(Duration::from_micros(1)) as i64;
        assert!(state.offset < -microsecond / 2 && state.offset > -1000 * microsecond);

        // The clock keeps the offset after the end of the steering.
        clock.steer(|episode| episode.gross_rate = 0);
        assert!(clock.state().offset <= state.offset);
        assert!(clock.now() < clock.physical());
    }

    #[test]
    fn a_program_changes_the_two_parts_of_the_offset() {
        let clock = Clock::default();
        clock.set_difference(500);
        clock.adjust_offset(-20);
        let state = clock.state();
        assert_eq!((state.offset, state.logical_offset), (-20, 480));
        // The change of the time keeps the offset of the steering.
        clock.set(state.physical);
        assert_eq!(clock.state().offset, -20);
    }
}
