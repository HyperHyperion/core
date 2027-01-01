// SPDX-License-Identifier: QPL-1.0

//! The host threads that run channel programs.
//!
//! A device can wait for a long time, for example for the input of an operator. Thus the number
//! of threads has no limit: if all threads are busy, a new request starts a new thread. A
//! thread that has no work for some time ends.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// The time after which a thread without work ends.
const IDLE_TIME: Duration = Duration::from_secs(30);

/// The work for a thread.
type Work = Box<dyn FnOnce() + Send>;

/// Work in the queue.
struct Entry {
    /// A large number is first. Equal priorities stay in sequence.
    rank: (u16, Reverse<u64>),
    work: Work,
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank.cmp(&other.rank)
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.rank == other.rank
    }
}

impl Eq for Entry {}

/// The queue and the number of threads.
#[derive(Default)]
struct Queue {
    entries: BinaryHeap<Entry>,
    /// The number of entries that the queue had since the start.
    sequence: u64,
    /// The number of threads that wait for work.
    idle: usize,
}

/// The data that the threads share.
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    arrived: Condvar,
}

impl Shared {
    /// Returns the queue.
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does work until there is none for some time. Each thread runs this function.
    fn serve(&self) {
        let mut queue = self.lock();
        loop {
            if let Some(entry) = queue.entries.pop() {
                drop(queue);
                (entry.work)();
                queue = self.lock();
                continue;
            }
            queue.idle += 1;
            let result = self
                .arrived
                .wait_timeout_while(queue, IDLE_TIME, |queue| queue.entries.is_empty())
                .unwrap_or_else(PoisonError::into_inner);
            queue = result.0;
            queue.idle -= 1;
            if result.1.timed_out() {
                return;
            }
        }
    }
}

/// The threads that do work in sequence of its priority.
#[derive(Clone, Default)]
pub(crate) struct Workers(Arc<Shared>);

impl Workers {
    /// Gives work to a thread. This function does not wait.
    ///
    /// - `priority`: the priority. Work with a large number is first.
    /// - `work`: the work.
    pub(crate) fn submit(&self, priority: u16, work: impl FnOnce() + Send + 'static) {
        let mut queue = self.0.lock();
        queue.sequence += 1;
        let rank = (priority, Reverse(queue.sequence));
        queue.entries.push(Entry { rank, work: Box::new(work) });
        if queue.idle >= queue.entries.len() {
            drop(queue);
            self.0.arrived.notify_one();
            return;
        }
        drop(queue);
        let shared = Arc::clone(&self.0);
        thread::Builder::new()
            .name("channel".to_owned())
            .spawn(move || shared.serve())
            .expect("the host can start a thread");
    }
}
