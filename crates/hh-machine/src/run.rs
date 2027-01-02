// SPDX-License-Identifier: QPL-1.0

//! Runs the CPUs of a machine, each in its own host thread.
//!
//! A CPU that cannot continue waits for a signal from a different CPU, or for an interruption
//! from a channel. The run ends when all CPUs wait, no signal is pending and no channel program
//! runs, because then nothing can start a CPU. If the run has no time limit, it ends only when the
//! operator interrupts it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use hh_processor::signals::SignalGroup;
use hh_processor::system::System;
use hh_processor::{Exit, Observer, Processor};

/// The number of instructions between two tests of the time limit.
const BUDGET: u64 = 1_000_000;
/// The time between two tests of a CPU that waits, if the run has no time limit.
const LONG_WAIT: Duration = Duration::from_secs(3600);

/// Ends [`Machine::serve`](crate::Machine::serve) from a different host thread.
#[derive(Clone, Debug)]
pub struct Interrupter {
    is_requested: Arc<AtomicBool>,
    signals: Arc<SignalGroup>,
}

impl Interrupter {
    /// Makes an interrupter with no request.
    ///
    /// - `signals`: the connection to the CPUs.
    pub(crate) fn new(signals: Arc<SignalGroup>) -> Self {
        Self { is_requested: Arc::default(), signals }
    }

    /// Requests the end of [`Machine::serve`](crate::Machine::serve). If that function does not
    /// run, its next call returns immediately.
    pub fn interrupt(&self) {
        self.is_requested.store(true, Ordering::Release);
        self.signals.wake_all();
    }

    /// Returns true if there is a request.
    fn is_requested(&self) -> bool {
        self.is_requested.load(Ordering::Acquire)
    }

    /// Removes the request.
    pub(crate) fn accept(&self) {
        self.is_requested.store(false, Ordering::Release);
    }
}

/// The reason why a CPU cannot continue, and the number of instructions at that time. Thus the
/// observer receives each halt only one time, also if many runs occur after it.
pub(crate) type Halt = (Exit, u64);

/// The data that the host threads of one run share.
pub(crate) struct Run<'a> {
    system: &'a System,
    observer: &'a Mutex<dyn Observer>,
    interrupter: &'a Interrupter,
    /// The number of CPUs that can continue, or `None` after the end of the run.
    active: Mutex<Option<usize>>,
    begin: Instant,
    /// The time limit. Without it, the run ends when the operator interrupts it.
    limit: Option<Duration>,
}

impl<'a> Run<'a> {
    /// Makes the data for a run.
    ///
    /// - `system`: the data that the CPUs share.
    /// - `observer`: receives the news that a CPU cannot continue.
    /// - `interrupter`: ends the run if there is no time limit.
    /// - `begin`: the time from which the limit counts.
    /// - `limit`: the time limit.
    pub(crate) fn new(
        system: &'a System,
        observer: &'a Mutex<dyn Observer>,
        interrupter: &'a Interrupter,
        begin: Instant,
        limit: Option<Duration>,
    ) -> Self {
        Self { system, observer, interrupter, active: Mutex::new(None), begin, limit }
    }

    /// Returns the number of CPUs that can continue.
    fn active(&self) -> MutexGuard<'_, Option<usize>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the time until the end of the run. It is zero if the run must end now.
    fn remaining(&self) -> Duration {
        match self.limit {
            Some(limit) => limit.saturating_sub(self.begin.elapsed()),
            None if self.interrupter.is_requested() => Duration::ZERO,
            None => LONG_WAIT,
        }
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
    /// - `last_halt`: the last halt that the observer received from this CPU.
    fn drive(&self, cpu: &mut dyn Processor, last_halt: &mut Option<Halt>) -> Exit {
        loop {
            cpu.port().acknowledge();
            let exit = cpu.run(BUDGET);
            self.report(cpu, exit, last_halt);
            let remaining = self.remaining();
            if remaining.is_zero() {
                return exit;
            }
            match exit {
                Exit::Budget => {}
                Exit::Wait { interruptible: true } if let Some(time) = cpu.wait_time() => {
                    cpu.port().wait(time.min(remaining));
                }
                Exit::ChangeMode(_) | Exit::Restart(_) => {
                    self.end(&mut self.active());
                    return exit;
                }
                // Only a signal can start this CPU.
                _ if !self.wait_for_signal(cpu, remaining) => return exit,
                _ => {}
            }
        }
    }

    /// Tells the observer if the CPU cannot continue and no interruption can change this.
    ///
    /// - `cpu`: the CPU.
    /// - `exit`: the reason why the CPU returned.
    /// - `last_halt`: see [`Run::drive`].
    fn report(&self, cpu: &dyn Processor, exit: Exit, last_halt: &mut Option<Halt>) {
        let is_halt = matches!(
            exit,
            Exit::Wait { interruptible: false } | Exit::ProgramLoop | Exit::Unsupported(_)
        );
        let halt = is_halt.then(|| (exit, cpu.instruction_count()));
        if is_halt && halt != *last_halt {
            let mut observer = self.observer.lock().unwrap_or_else(PoisonError::into_inner);
            observer.halted(cpu.port().address(), exit, &cpu.psw());
        }
        *last_halt = halt;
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
            let can_change = || {
                self.limit.is_none()
                    || self.system.channels.is_busy()
                    || self.system.signals.has_news()
            };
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

    /// Runs CPUs until no CPU can continue, or until the limit. The result contains the last
    /// exit of each CPU.
    ///
    /// - `cpus`: the CPUs.
    /// - `halts`: for each CPU, the last halt that the observer received.
    pub(crate) fn drive_all(
        &self,
        cpus: &mut [Box<dyn Processor>],
        halts: &mut Vec<Option<Halt>>,
    ) -> Vec<Exit> {
        *self.active() = Some(cpus.len());
        halts.resize(cpus.len(), None);
        let mut pairs = cpus.iter_mut().zip(halts);
        let Some((first, first_halt)) = pairs.next() else { return Vec::new() };
        thread::scope(|scope| {
            let others: Vec<_> =
                pairs.map(|(cpu, halt)| scope.spawn(|| self.drive(&mut **cpu, halt))).collect();
            // The first CPU uses the current host thread.
            let mut exits = vec![self.drive(&mut **first, first_halt)];
            exits.extend(others.into_iter().map(|thread| match thread.join() {
                Ok(exit) => exit,
                Err(panic) => std::panic::resume_unwind(panic),
            }));
            exits
        })
    }
}
