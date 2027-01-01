// SPDX-License-Identifier: QPL-1.0

//! Runs the CPUs of a machine, each in its own host thread.
//!
//! A CPU that cannot continue waits for a signal from a different CPU, or for an interruption
//! from a channel. The run ends when all CPUs wait, no signal is pending and no channel program
//! runs, because then nothing can start a CPU.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use hh_processor::system::System;
use hh_processor::{Exit, Processor};

/// The number of instructions between two tests of the time limit.
const BUDGET: u64 = 1_000_000;

/// The data that the host threads of one run share.
struct Run<'a> {
    system: &'a System,
    /// The number of CPUs that can continue, or `None` after the end of the run.
    active: Mutex<Option<usize>>,
    begin: Instant,
    limit: Duration,
}

impl Run<'_> {
    /// Returns the number of CPUs that can continue.
    fn active(&self) -> MutexGuard<'_, Option<usize>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the run for all CPUs.
    ///
    /// - `active`: the number of CPUs that can continue.
    fn end(&self, active: &mut Option<usize>) {
        *active = None;
        self.system.signals.wake_all();
    }

    /// Runs one CPU until the end of the run.
    ///
    /// - `cpu`: the CPU.
    fn drive(&self, cpu: &mut dyn Processor) -> Exit {
        loop {
            cpu.port().acknowledge();
            let exit = cpu.run(BUDGET);
            let remaining = self.limit.saturating_sub(self.begin.elapsed());
            if remaining.is_zero() {
                return exit;
            }
            match exit {
                Exit::Budget => {}
                Exit::Wait { interruptible: true } if let Some(time) = cpu.wait_time() => {
                    cpu.port().wait(time.min(remaining));
                }
                Exit::ChangeMode(_) => {
                    self.end(&mut self.active());
                    return exit;
                }
                // Only a signal can start this CPU.
                _ if !self.wait_for_signal(cpu, remaining) => return exit,
                _ => {}
            }
        }
    }

    /// Waits until a CPU that cannot continue receives a signal. It returns false if the run
    /// ended.
    ///
    /// - `cpu`: the CPU.
    /// - `remaining`: the time limit.
    fn wait_for_signal(&self, cpu: &dyn Processor, remaining: Duration) -> bool {
        {
            let mut active = self.active();
            *active = active.map(|count| count - 1);
            // A CPU becomes active before it acknowledges a signal, and it needs the lock to
            // become active. Thus the result of `has_news` stays correct. The channels send
            // their last signal before or after the change of `is_busy`, and this also ends the
            // wait below.
            let can_change = || self.system.channels.is_busy() || self.system.signals.has_news();
            if *active == Some(0) && !can_change() {
                self.end(&mut active);
            }
            if active.is_none() {
                return false;
            }
        }
        cpu.port().wait(remaining);
        let mut active = self.active();
        *active = active.map(|count| count + 1);
        active.is_some()
    }
}

/// Runs CPUs until no CPU can continue, or until the time limit. The result contains the
/// last exit of each CPU.
///
/// - `cpus`: the CPUs.
/// - `system`: the data that the CPUs share.
/// - `limit`: the time limit.
pub(crate) fn run(cpus: &mut [Box<dyn Processor>], system: &System, limit: Duration) -> Vec<Exit> {
    let active = Mutex::new(Some(cpus.len()));
    let run = &Run { system, active, begin: Instant::now(), limit };
    let Some((first, others)) = cpus.split_first_mut() else { return Vec::new() };
    thread::scope(|scope| {
        let others: Vec<_> =
            others.iter_mut().map(|cpu| scope.spawn(|| run.drive(&mut **cpu))).collect();
        // The first CPU uses the current host thread.
        let mut exits = vec![run.drive(&mut **first)];
        exits.extend(others.into_iter().map(|thread| match thread.join() {
            Ok(exit) => exit,
            Err(panic) => std::panic::resume_unwind(panic),
        }));
        exits
    })
}
