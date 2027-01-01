// SPDX-License-Identifier: QPL-1.0

//! Requests that one CPU sends to all others: to delete their saved results of address
//! translation, or to wait for a short time.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;

/// The state of one CPU. Each CPU has its own host cache line.
#[derive(Debug, Default)]
#[repr(align(64))]
struct State {
    /// The CPU executes instructions.
    is_active: AtomicBool,
    /// The number of the last request that the CPU completed.
    completed: AtomicU64,
}

impl State {
    /// Returns true if the CPU cannot continue before it sees a request.
    ///
    /// - `request`: the number of the request.
    fn has_seen(&self, request: u64) -> bool {
        !self.is_active.load(Ordering::SeqCst) || self.completed.load(Ordering::Acquire) >= request
    }
}

/// The CPUs that share one main storage.
#[derive(Debug, Default)]
pub struct CpuGroup {
    /// The number of requests of all types.
    requests: AtomicU64,
    /// The number of requests to delete the saved results.
    purges: AtomicU64,
    /// One CPU is active, and all others wait.
    is_paused: AtomicBool,
    /// A CPU that no longer exists leaves an empty element.
    states: Mutex<Vec<Weak<State>>>,
}

impl CpuGroup {
    /// Adds a CPU to the group. It stays in the group until the caller drops the result.
    ///
    /// - `group`: the group.
    pub fn join(group: &Arc<Self>) -> Member {
        let state = Arc::new(State::default());
        let mut states = group.states.lock().unwrap_or_else(PoisonError::into_inner);
        states.retain(|state| state.strong_count() > 0);
        states.push(Arc::downgrade(&state));
        Member {
            group: Arc::clone(group),
            state,
            purges: Cell::new(group.purges.load(Ordering::SeqCst)),
            pauses_others: Cell::new(false),
        }
    }
}

/// One CPU in a [`CpuGroup`].
///
/// A CPU calls [`Member::enter`] before it executes instructions, and
/// [`Member::leave`] after. Between instructions, it calls [`Member::has_request`]
/// again and again. Thus the CPU that sends a request does not wait for a CPU that is
/// stopped.
#[derive(Debug)]
pub struct Member {
    group: Arc<CpuGroup>,
    state: Arc<State>,
    /// The number of requests to delete saved results that the CPU saw.
    purges: Cell<u64>,
    /// This CPU is the one for which all others wait.
    pauses_others: Cell<bool>,
}

impl Member {
    /// Tells the group that the CPU executes instructions. It returns true if the CPU
    /// must first delete its saved results.
    pub fn enter(&self) -> bool {
        // This store must be visible before the function reads the number of requests.
        // A CPU that sends a request does these two steps in the opposite sequence.
        // Thus one of the two CPUs always sees the other.
        self.state.is_active.store(true, Ordering::SeqCst);
        self.has_request()
    }

    /// Tells the group that the CPU stops, and does not use saved results. The CPU must not
    /// pause the others at this time.
    pub fn leave(&self) {
        debug_assert!(!self.pauses_others.get());
        self.state.is_active.store(false, Ordering::Release);
    }

    /// Completes the requests of other CPUs. It waits while a different CPU pauses the
    /// group. It returns true one time after one or more requests to delete the saved
    /// results. The caller must then do this before the next access to storage.
    ///
    /// The CPU must not use a saved result in the time of this call. Thus call it only
    /// between two instructions.
    #[inline]
    pub fn has_request(&self) -> bool {
        let request = self.group.requests.load(Ordering::SeqCst);
        self.state.completed.load(Ordering::Relaxed) != request && self.complete_requests()
    }

    /// Does the function of [`Member::has_request`] if there is a request.
    #[cold]
    fn complete_requests(&self) -> bool {
        loop {
            let request = self.group.requests.load(Ordering::SeqCst);
            self.state.completed.store(request, Ordering::SeqCst);
            // A different CPU can pause the group immediately after the first. Thus
            // complete the new request in each pass.
            if self.pauses_others.get() || !self.group.is_paused.load(Ordering::SeqCst) {
                break;
            }
            thread::yield_now();
        }
        let purges = self.group.purges.load(Ordering::SeqCst);
        self.purges.replace(purges) != purges
    }

    /// Sends a request, and waits until no other CPU uses a saved result from before
    /// the call. The caller must then delete its own saved results, because a different
    /// CPU can send a request at the same time.
    pub fn purge_others(&self) {
        // The CPU that sees the request must also see that its type is a purge.
        self.group.purges.fetch_add(1, Ordering::SeqCst);
        self.wait_for_others();
    }

    /// Causes all other CPUs to wait between two instructions, until the caller calls
    /// [`Member::resume_others`]. Thus the caller can make many changes to storage that the
    /// others see as one change.
    ///
    /// It returns true if the caller must first delete its saved results, as
    /// [`Member::has_request`] does.
    #[must_use]
    pub fn pause_others(&self) -> bool {
        let mut must_purge = false;
        let is_paused = &self.group.is_paused;
        while is_paused.compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed).is_err()
        {
            must_purge |= self.complete_requests();
        }
        self.pauses_others.set(true);
        self.wait_for_others() | must_purge
    }

    /// Lets the other CPUs continue. If this CPU did not pause them, the function does
    /// nothing.
    pub fn resume_others(&self) {
        if self.pauses_others.replace(false) {
            self.group.is_paused.store(false, Ordering::SeqCst);
        }
    }

    /// Returns true after [`Member::pause_others`], until [`Member::resume_others`].
    pub fn pauses_others(&self) -> bool {
        self.pauses_others.get()
    }

    /// Sends a request, and waits until each other CPU saw it or is not active. It returns
    /// true if this CPU must delete its saved results.
    fn wait_for_others(&self) -> bool {
        let request = self.group.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let others: Vec<Arc<State>> = {
            let states = self.group.states.lock().unwrap_or_else(PoisonError::into_inner);
            let states = states.iter().filter_map(Weak::upgrade);
            let others = states.filter(|state| !Arc::ptr_eq(state, &self.state));
            others.filter(|other| !other.has_seen(request)).collect()
        };
        // Two CPUs can wait for each other. Thus complete the other requests.
        let mut must_purge = self.has_request();
        for other in others {
            while !other.has_seen(request) {
                must_purge |= self.has_request();
                thread::yield_now();
            }
        }
        must_purge
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.resume_others();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_reaches_each_cpu_one_time() {
        let group = Arc::new(CpuGroup::default());
        let (first, second) = (CpuGroup::join(&group), CpuGroup::join(&group));
        assert!(!second.enter());
        second.leave();
        first.purge_others();
        first.purge_others();
        assert!(second.enter());
        assert!(!second.has_request());
    }

    /// Each CPU has a copy of a shared number. A CPU that changes the number sends a
    /// request. Thus no CPU can use an old copy after that.
    #[test]
    fn no_cpu_uses_an_old_result() {
        const CPUS: usize = 4;
        let group = Arc::new(CpuGroup::default());
        let (current, oldest) = (AtomicU64::new(0), AtomicU64::new(0));
        let members: Vec<_> = (0..CPUS).map(|_| CpuGroup::join(&group)).collect();
        thread::scope(|scope| {
            for (number, member) in members.into_iter().enumerate() {
                let (current, oldest) = (&current, &oldest);
                scope.spawn(move || {
                    let mut copy = None;
                    for step in 0..4000 {
                        if step % 50 == 0 && member.enter() || member.has_request() {
                            copy = None;
                        }
                        let permitted = oldest.load(Ordering::SeqCst);
                        let used = *copy.get_or_insert_with(|| current.load(Ordering::SeqCst));
                        assert!(used >= permitted);
                        if step % 100 == number * 20 {
                            let new = current.fetch_add(1, Ordering::SeqCst) + 1;
                            member.purge_others();
                            copy = None;
                            oldest.fetch_max(new, Ordering::SeqCst);
                        }
                        if step % 50 == 49 {
                            member.leave();
                        }
                    }
                });
            }
        });
        assert_eq!(oldest.into_inner(), current.into_inner());
    }

    /// Each CPU changes two numbers one after the other while the others wait. Thus no CPU
    /// sees one change without the other.
    #[test]
    fn a_pause_makes_two_changes_one() {
        const CPUS: usize = 4;
        let group = Arc::new(CpuGroup::default());
        let (first, second) = (AtomicU64::new(0), AtomicU64::new(0));
        let members: Vec<_> = (0..CPUS).map(|_| CpuGroup::join(&group)).collect();
        thread::scope(|scope| {
            for member in members {
                let (first, second) = (&first, &second);
                scope.spawn(move || {
                    member.enter();
                    for step in 0..2000 {
                        member.has_request();
                        let value = first.load(Ordering::Relaxed);
                        assert_eq!(second.load(Ordering::Relaxed), value);
                        if step % 20 == 0 {
                            let _ = member.pause_others();
                            first.fetch_add(1, Ordering::Relaxed);
                            thread::yield_now();
                            second.fetch_add(1, Ordering::Relaxed);
                            member.resume_others();
                        }
                        if step % 50 == 0 {
                            member.purge_others();
                        }
                    }
                    member.leave();
                });
            }
        });
        assert_eq!(first.into_inner(), 100 * CPUS as u64);
    }
}
