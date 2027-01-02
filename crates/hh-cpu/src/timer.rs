// SPDX-License-Identifier: QPL-1.0
// EXTERNAL.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// CLOCK.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from external.c and clock.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The timers of a CPU, and the external interruptions that they cause.
//!
//! The run loop examines the timers after a small number of instructions, and
//! after each instruction that can permit an interruption. Thus the CPU does not
//! read the host clock for each instruction.

use std::time::Duration;

use hh_processor::Clock;

use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::interpretive::Host;

/// The interruption code of an emergency signal.
const EMERGENCY_SIGNAL: u16 = 0x1201;
/// The external interruption code of the interrupt key.
const INTERRUPT_KEY: u16 = 0x0040;
/// The interruption code of an external call.
const EXTERNAL_CALL: u16 = 0x1202;
/// The interruption code of the service processor.
const SERVICE_SIGNAL: u16 = 0x2401;
/// The place of the parameter of an external interruption in the prefix area.
const EXTERNAL_PARAMETER: u64 = 0x80;
/// The interruption code of the interval timer.
const INTERVAL_TIMER_CODE: u16 = 0x0080;

/// The system-mask bit that permits external interruptions.
const EXTERNAL_MASK: u8 = 0x01;
/// The real address of the interval timer.
const INTERVAL_TIMER: u64 = 0x50;
/// The interval timer counts down by 76800 each second. This is the number of TOD
/// units in three counts.
const UNITS_IN_THREE_COUNTS: u64 = 160_000;

/// The timers of one CPU.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Timers {
    /// The TOD value after which the clock comparator causes an interruption.
    comparator: u64,
    /// The elapsed time at which the CPU timer is zero.
    expiry: u64,
    /// The elapsed time of the last change of the interval timer, in units of one
    /// third of a TOD unit.
    interval_mark: u64,
    /// The interval timer became negative, and no interruption occurred.
    interval_pending: bool,
}

/// A source of external interruptions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Source {
    /// The external interruption code.
    code: u16,
    /// The bit in control register 0 that permits the interruption.
    mask: u64,
    /// The time until the interruption, in TOD units.
    delay: u64,
}

impl<A: Arch> Cpu<A> {
    /// Sets all timers to zero.
    pub(crate) fn reset_timers(&mut self) {
        let elapsed = self.clock.elapsed();
        self.timers = Timers { expiry: elapsed, interval_mark: elapsed * 3, ..Timers::default() };
    }

    /// Returns the clock comparator.
    pub fn clock_comparator(&self) -> u64 {
        self.timers.comparator
    }

    /// Changes the clock comparator.
    ///
    /// - `value`: the TOD value after which an interruption occurs.
    pub fn set_clock_comparator(&mut self, value: u64) {
        self.timers.comparator = value;
        self.attention = true;
    }

    /// Returns the CPU timer. It counts down. Bit 51 is one microsecond.
    pub fn cpu_timer(&self) -> i64 {
        self.timers.expiry.wrapping_sub(self.clock.elapsed()) as i64
    }

    /// Changes the CPU timer.
    ///
    /// - `value`: the new value. A negative value causes an interruption.
    pub fn set_cpu_timer(&mut self, value: i64) {
        self.timers.expiry = self.clock.elapsed().wrapping_add(value as u64);
        self.attention = true;
    }

    /// Returns the sources that the control registers permit, in the sequence of
    /// their priority.
    fn external_sources(&self) -> impl Iterator<Item = Source> {
        // A signal that a different CPU sent causes an interruption immediately.
        let signal =
            |is_pending: bool, code, mask| is_pending.then_some(Source { code, mask, delay: 0 });
        let key = signal(self.system.has_interrupt_key(), INTERRUPT_KEY, Cr0::INTERRUPT_KEY);
        let emergency = signal(self.port.has_emergency(), EMERGENCY_SIGNAL, Cr0::EMERGENCY_SIGNAL);
        let call = signal(self.port.has_external_call(), EXTERNAL_CALL, Cr0::EXTERNAL_CALL);
        let comparator = Source {
            code: 0x1004,
            mask: Cr0::CLOCK_COMPARATOR,
            // The interruption occurs when the clock is more than the comparator.
            delay: match self.timers.comparator.checked_sub(self.time()) {
                Some(delay) => delay.saturating_add(1),
                None => 0,
            },
        };
        let timer = Source {
            code: 0x1005,
            mask: Cr0::CPU_TIMER,
            delay: self.cpu_timer().saturating_add(1).max(0) as u64,
        };
        let interval = self.has_interval_timer().then(|| Source {
            code: INTERVAL_TIMER_CODE,
            mask: Cr0::INTERVAL_TIMER,
            delay: self.interval_delay(),
        });
        let service =
            signal(self.system.service.has_interruption(), SERVICE_SIGNAL, Cr0::SERVICE_SIGNAL);
        let permitted = self.control[0];
        [key, emergency, call, Some(comparator), Some(timer), interval, service]
            .into_iter()
            .flatten()
            .filter(move |source| permitted & source.mask != 0)
    }

    /// Returns true if the PSW permits external interruptions.
    fn permits_external(&self) -> bool {
        self.psw.system_mask & EXTERNAL_MASK != 0
    }

    /// Returns true if an external interruption must occur now.
    pub(crate) fn has_external(&self) -> bool {
        self.pending_external().is_some()
    }

    /// Returns true if the CPU has an interval timer.
    pub(crate) fn has_interval_timer(&self) -> bool {
        A::HAS_INTERVAL_TIMER && self.host.as_deref().is_none_or(Host::has_interval_timer)
    }

    /// Starts the interval timer of a virtual machine.
    ///
    /// - `is_pending`: an interruption was pending when the virtual machine stopped.
    /// - `idle`: the time in which the virtual machine did not execute. Its first 20 bits are
    ///   a number of microseconds.
    pub(crate) fn load_interval_timer(&mut self, is_pending: bool, idle: u32) {
        /// The units of the field in one count of the timer.
        const UNITS_IN_COUNT: u32 = 3333 * 16;
        self.timers.interval_mark = self.clock.elapsed() * 3;
        self.timers.interval_pending = is_pending;
        self.subtract_from_interval_timer(idle / UNITS_IN_COUNT);
    }

    /// Returns true if an interruption of the interval timer is pending. The virtual machine
    /// stops, and its host program keeps the interruption.
    pub(crate) fn take_interval_interruption(&mut self) -> bool {
        if self.has_interval_timer() {
            self.update_interval_timer();
        }
        std::mem::take(&mut self.timers.interval_pending)
    }

    /// Returns the code of the interruption that must occur now.
    fn pending_external(&self) -> Option<u16> {
        if !self.permits_external() {
            return None;
        }
        self.external_sources().find(|source| source.delay == 0).map(|source| source.code)
    }

    /// Updates the interval timer, and does an external interruption if one is
    /// pending and permitted. It returns true if an interruption occurred.
    pub(crate) fn take_external(&mut self) -> bool {
        if self.has_interval_timer() {
            self.update_interval_timer();
        }
        let Some(code) = self.pending_external() else { return false };
        let mut sender = None;
        match code {
            INTERVAL_TIMER_CODE => self.timers.interval_pending = false,
            // A different CPU can accept this interruption first.
            INTERRUPT_KEY if !self.system.take_interrupt_key() => return false,
            SERVICE_SIGNAL => match self.system.service.take_interruption() {
                Some(parameter) => {
                    // The parameter contains the address of a control block, or only flags.
                    // Prefixing also changes an absolute address into a real one.
                    let real = if parameter < 8 {
                        parameter
                    } else {
                        self.absolute(parameter.into()) as u32
                    };
                    self.store_in_prefix(EXTERNAL_PARAMETER, real);
                }
                None => return false,
            },
            EMERGENCY_SIGNAL => sender = self.port.take_emergency(),
            EXTERNAL_CALL => sender = self.port.take_external_call(),
            _ => {}
        }
        self.external_interruption(code, sender);
        true
    }

    /// Does a pending interruption before the current instruction, if it is
    /// permitted. An instruction that stores a timer uses this, so that a program
    /// does not see a timer that must have caused an interruption. It returns true
    /// if the handler must stop.
    pub fn yield_to_timer(&mut self) -> bool {
        let pending = self.pending_external().is_some();
        if pending {
            self.repeat_instruction();
            self.attention = true;
        }
        pending
    }

    /// Returns the time until a timer can end the wait state.
    pub(crate) fn time_to_interruption(&self) -> Option<Duration> {
        if !self.permits_external() {
            return None;
        }
        self.external_sources().map(|source| source.delay).min().map(Clock::duration)
    }

    /// Returns the time until the interval timer becomes negative, in TOD units.
    fn interval_delay(&self) -> u64 {
        if self.timers.interval_pending {
            return 0;
        }
        match self.storage.load::<u32>(self.prefix_place(INTERVAL_TIMER)) {
            Ok(value) if value as i32 >= 0 => (u64::from(value) + 1) * UNITS_IN_THREE_COUNTS / 3,
            _ => u64::MAX,
        }
    }

    /// Subtracts the elapsed time from the interval timer in main storage.
    fn update_interval_timer(&mut self) {
        let elapsed = (self.clock.elapsed() * 3).wrapping_sub(self.timers.interval_mark);
        let counts = elapsed / UNITS_IN_THREE_COUNTS;
        if counts == 0 {
            return;
        }
        self.timers.interval_mark += counts * UNITS_IN_THREE_COUNTS;
        self.subtract_from_interval_timer(counts as u32);
    }

    /// Subtracts a number from the interval timer in main storage.
    ///
    /// - `counts`: the number.
    fn subtract_from_interval_timer(&mut self, counts: u32) {
        let address = self.prefix_place(INTERVAL_TIMER);
        let Ok(old) = self.storage.load::<u32>(address) else { return };
        let new = old.wrapping_sub(counts);
        // The timer became negative if the sign changed from plus to minus.
        self.timers.interval_pending |= !old & new & 0x8000_0000 != 0;
        // The load found the address. Thus the store cannot fail.
        let _ = self.storage.store(address, new);
    }
}
