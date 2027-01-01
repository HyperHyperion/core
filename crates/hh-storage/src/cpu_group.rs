// SPDX-License-Identifier: QPL-1.0

//! Requests that one CPU sends to all others: to delete their saved results of address
//! translation.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The state of one CPU. Each CPU has its own host cache line.
#[derive(Debug, Default)]
#[repr(align(64))]
struct State {
    /// The CPU executes instructions.
    is_active: AtomicBool,
    /// The number of the last request that the CPU completed.
    completed: AtomicU64,
}

/// The CPUs that share one main storage.
#[derive(Debug, Default)]
pub struct CpuGroup {
    /// The number of requests.
    requests: AtomicU64,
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
        Member { group: Arc::clone(group), state }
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

    /// Tells the group that the CPU stops, and does not use saved results.
    pub fn leave(&self) {
        self.state.is_active.store(false, Ordering::Release);
    }

    /// Returns true one time after one or more requests. The caller must then delete
    /// its saved results before the next access to storage.
    ///
    /// The CPU must not use a saved result in the time of this call. Thus call it only
    /// between two instructions.
    pub fn has_request(&self) -> bool {
        let request = self.group.requests.load(Ordering::SeqCst);
        if self.state.completed.load(Ordering::Relaxed) == request {
            return false;
        }
        self.state.completed.store(request, Ordering::Release);
        true
    }

    /// Sends a request, and waits until no other CPU uses a saved result from before
    /// the call. The caller must then delete its own saved results, because a different
    /// CPU can send a request at the same time.
    pub fn purge_others(&self) {
        let request = self.group.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let others: Vec<Arc<State>> = {
            let states = self.group.states.lock().unwrap_or_else(PoisonError::into_inner);
            let states = states.iter().filter_map(Weak::upgrade);
            states.filter(|state| !Arc::ptr_eq(state, &self.state)).collect()
        };
        for other in others {
            while other.is_active.load(Ordering::SeqCst)
                && other.completed.load(Ordering::Acquire) < request
            {
                // Two CPUs can wait for each other. Thus complete the other request.
                self.has_request();
                std::thread::yield_now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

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
}
