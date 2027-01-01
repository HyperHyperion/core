// SPDX-License-Identifier: QPL-1.0
// CLOCK.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from clock.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The steering of the time-of-day clock.
//!
//! The control program can make the clock faster or slower by a small quantity. Thus the
//! clock agrees with an external time source, and does not go back.

/// The steering rate is a number that contains this number of bits after the binary point.
const RATE_SCALE: u32 = 44;

/// A period in which the steering rate does not change. All times are in TOD units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Episode {
    /// The time of the physical clock at the start of the episode.
    pub start: u64,
    /// The TOD offset at the start of the episode.
    pub base: i64,
    /// The rate that corrects the error of the oscillator.
    pub fine_rate: i32,
    /// The rate that corrects all other errors.
    pub gross_rate: i32,
}

impl Episode {
    /// Returns the sum of the two rates.
    pub(crate) fn rate(&self) -> i32 {
        self.fine_rate.wrapping_add(self.gross_rate)
    }

    /// Returns the TOD offset: the difference between the steered clock and the physical
    /// clock.
    ///
    /// - `physical`: the time of the physical clock.
    pub(crate) fn offset(&self, physical: u64) -> i64 {
        let age = i128::from(physical.wrapping_sub(self.start));
        self.base.wrapping_add(((age * i128::from(self.rate())) >> RATE_SCALE) as i64)
    }
}

/// The parts of the difference between the physical clock and the time-of-day clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Steering {
    /// The episode before the current one.
    pub old: Episode,
    /// The current episode.
    pub new: Episode,
    /// The TOD epoch difference. It is not a result of the steering.
    pub difference: i64,
}

impl Steering {
    /// Starts an episode immediately. The TOD offset does not change, if `change` does not
    /// change it.
    ///
    /// - `physical`: the time of the physical clock.
    /// - `change`: changes the new episode.
    pub(crate) fn start_episode(&mut self, physical: u64, change: impl FnOnce(&mut Episode)) {
        self.old = self.new;
        self.new.base = self.old.offset(physical);
        self.new.start = physical;
        change(&mut self.new);
    }

    /// Returns the difference between the time-of-day clock and the physical clock.
    ///
    /// - `physical`: the time of the physical clock.
    pub(crate) fn logical_offset(&self, physical: u64) -> i64 {
        self.new.offset(physical).wrapping_add(self.difference)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The number of units in which the offset changes by one unit.
    const INTERVAL: u64 = 1 << 14;
    const RATE: i32 = 1 << (RATE_SCALE - 14);

    #[test]
    fn a_new_episode_keeps_the_offset() {
        let mut steering = Steering { difference: 7, ..Steering::default() };
        steering.start_episode(1000, |episode| episode.fine_rate = -RATE);
        assert_eq!(steering.logical_offset(1000), 7);
        assert_eq!(steering.logical_offset(1000 + INTERVAL * 10), 7 - 10);

        // The two rates are opposite. Thus the offset does not change after this time.
        steering.start_episode(1000 + INTERVAL * 10, |episode| episode.gross_rate = RATE);
        assert_eq!(steering.logical_offset(1 << 50), 7 - 10);
        let old = Episode { start: 1000, base: 0, fine_rate: -RATE, gross_rate: 0 };
        assert_eq!(steering.old, old);
    }
}
