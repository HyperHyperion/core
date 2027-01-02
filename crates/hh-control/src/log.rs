// SPDX-License-Identifier: QPL-1.0

//! The events of the machine, in their sequence.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use hh_system::{Event, Listener};

/// The number of events that the log keeps.
const CAPACITY: usize = 10_000;
/// The largest number of events that a client gets at one time.
const LARGEST_GROUP: usize = 256;

/// An event, and its place in the sequence.
#[derive(Clone)]
pub(crate) struct Entry {
    /// The first event has the number 1.
    pub number: u64,
    pub time: SystemTime,
    pub event: Arc<Event>,
}

/// The data that changes.
#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    /// The number of the last event. Zero means that there was no event.
    last: u64,
    has_ended: bool,
}

/// Keeps the last events of the machine. It also gives each event to a different listener.
pub struct EventLog {
    state: Mutex<State>,
    changed: Condvar,
    next: Option<Arc<dyn Listener>>,
}

impl EventLog {
    /// Makes an empty log.
    ///
    /// - `next`: also receives each event.
    pub fn new(next: Option<Arc<dyn Listener>>) -> Self {
        Self { state: Mutex::default(), changed: Condvar::new(), next }
    }

    /// Locks the data.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the number of the last event.
    pub(crate) fn last(&self) -> u64 {
        self.lock().last
    }

    /// Returns true after the last event of the system.
    pub(crate) fn has_ended(&self) -> bool {
        self.lock().has_ended
    }

    /// Returns the last lines of the events.
    ///
    /// - `count`: the largest number of lines.
    pub(crate) fn last_lines(&self, count: usize) -> Vec<String> {
        let (mut lines, state) = (Vec::new(), self.lock());
        for entry in state.entries.iter().rev() {
            if lines.len() >= count {
                break;
            }
            lines.extend(entry.event.to_string().lines().rev().map(str::to_owned));
        }
        lines.truncate(count);
        lines.reverse();
        lines
    }

    /// Returns the next events. If there are none, this function waits for a short time.
    ///
    /// - `after`: the number of the last event that the caller has. The first event of the
    ///   result can have a number that is not the next one, if the log does not contain that
    ///   event anymore.
    /// - `limit`: the longest time to wait.
    pub(crate) fn after(&self, after: u64, limit: Duration) -> Vec<Entry> {
        let state = self.lock();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, limit, |state| state.last <= after && !state.has_ended)
            .unwrap_or_else(PoisonError::into_inner);
        let Range { start, end } = state.places(after);
        state.entries.range(start..end).cloned().collect()
    }
}

impl State {
    /// Returns the places of the next events in the queue.
    ///
    /// - `after`: see [`EventLog::after`].
    fn places(&self, after: u64) -> Range<usize> {
        let count = self.last.saturating_sub(after).min(self.entries.len() as u64) as usize;
        let start = self.entries.len() - count;
        start..start + count.min(LARGEST_GROUP)
    }
}

impl Listener for EventLog {
    fn event(&self, event: Event) {
        {
            let mut state = self.lock();
            state.last += 1;
            state.has_ended |= event == Event::Ended;
            if state.entries.len() == CAPACITY {
                state.entries.pop_front();
            }
            let number = state.last;
            let entry = Entry { number, time: SystemTime::now(), event: Arc::new(event.clone()) };
            state.entries.push_back(entry);
        }
        self.changed.notify_all();
        if let Some(next) = &self.next {
            next.event(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_keeps_the_last_events() {
        let log = EventLog::new(None);
        let numbers = |after| -> Vec<u64> {
            log.after(after, Duration::ZERO).iter().map(|entry| entry.number).collect()
        };
        assert!(numbers(0).is_empty());
        for _ in 0..3 {
            log.event(Event::Message(String::new()));
        }
        assert_eq!(numbers(0), [1, 2, 3]);
        assert_eq!(numbers(2), [3]);
        assert!(numbers(3).is_empty() && numbers(9).is_empty());
        for _ in 0..CAPACITY {
            log.event(Event::Message(String::new()));
        }
        let all = numbers(1);
        assert_eq!((all[0], all.len()), (4, LARGEST_GROUP));
        assert_eq!(log.last(), 3 + CAPACITY as u64);
    }
}
