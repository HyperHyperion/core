// SPDX-License-Identifier: QPL-1.0

//! The data from the network that the program did not read yet.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The state that the threads share.
#[derive(Default)]
struct State {
    data: Vec<u8>,
    /// The largest number of bytes.
    limit: usize,
    is_closed: bool,
}

impl State {
    /// Returns true if data cannot go into the area now, but can later.
    ///
    /// - `length`: the number of bytes.
    fn must_wait(&self, length: usize) -> bool {
        !self.is_closed && length <= self.limit && self.data.len() + length > self.limit
    }

    /// Adds data. It returns false if this is not possible.
    ///
    /// - `length`: the number of bytes that `append` adds.
    /// - `append`: adds the data at the end of the buffer.
    fn add(&mut self, length: usize, append: impl FnOnce(&mut Vec<u8>)) -> bool {
        let has_space = !self.is_closed && self.data.len() + length <= self.limit;
        if has_space {
            append(&mut self.data);
        }
        has_space
    }
}

/// An area that collects data of the network until the program reads them.
///
/// The area is one buffer in the format that the program gets. Thus each packet needs only one
/// copy, and no storage of its own.
pub struct Inbox {
    state: Mutex<State>,
    /// A notification tells that the state changed.
    changed: Condvar,
}

impl Inbox {
    /// Makes an empty area.
    ///
    /// - `limit`: the largest number of bytes.
    pub fn new(limit: usize) -> Self {
        let state = State { limit, ..State::default() };
        Self { state: Mutex::new(state), changed: Condvar::new() }
    }

    /// Changes the largest number of bytes.
    ///
    /// - `limit`: the number.
    pub fn set_limit(&self, limit: usize) {
        self.state().limit = limit;
        self.changed.notify_all();
    }

    /// Locks the state.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds data, and waits if there is not sufficient space. It returns false if the data are
    /// longer than the area, or after [`Inbox::close`].
    ///
    /// - `length`: the number of bytes that `append` adds.
    /// - `append`: adds the data at the end of the buffer.
    pub fn add(&self, length: usize, append: impl FnOnce(&mut Vec<u8>)) -> bool {
        let mut state = self
            .changed
            .wait_while(self.state(), |state| state.must_wait(length))
            .unwrap_or_else(PoisonError::into_inner);
        let is_added = state.add(length, append);
        self.changed.notify_all();
        is_added
    }

    /// Adds data. If there is not sufficient space, it waits for a given time. It returns false
    /// if the area did not accept the data.
    ///
    /// - `length`: the number of bytes that `append` adds.
    /// - `limit`: the time to wait.
    /// - `append`: adds the data at the end of the buffer.
    pub fn add_within(
        &self,
        length: usize,
        limit: Duration,
        append: impl FnOnce(&mut Vec<u8>),
    ) -> bool {
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), limit, |state| state.must_wait(length))
            .unwrap_or_else(PoisonError::into_inner);
        let is_added = state.add(length, append);
        self.changed.notify_all();
        is_added
    }

    /// Takes all data. It returns false if no data arrive in a given time.
    ///
    /// - `data`: the buffer. The function replaces its contents. The area then uses the storage
    ///   of this buffer.
    /// - `limit`: the time to wait.
    pub fn take(&self, data: &mut Vec<u8>, limit: Duration) -> bool {
        let (mut state, _) = self
            .changed
            .wait_timeout_while(self.state(), limit, |state| state.data.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        data.clear();
        std::mem::swap(&mut state.data, data);
        self.changed.notify_all();
        !data.is_empty()
    }

    /// Returns true if the area accepts data now.
    ///
    /// - `length`: the number of bytes.
    pub fn has_space(&self, length: usize) -> bool {
        let state = self.state();
        !state.is_closed && state.data.len() + length <= state.limit
    }

    /// Returns true if there are no data.
    pub fn is_empty(&self) -> bool {
        self.state().data.is_empty()
    }

    /// Removes all data.
    pub fn clear(&self) {
        self.state().data.clear();
        self.changed.notify_all();
    }

    /// Ends each call of [`Inbox::add`] that waits. The area then accepts no more data.
    pub fn close(&self) {
        self.state().is_closed = true;
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    /// The time to wait if the data are there already.
    const NOW: Duration = Duration::ZERO;

    #[test]
    fn a_full_area_waits_for_the_program() {
        let inbox = Inbox::new(4);
        let add = |text: &[u8]| inbox.add(text.len(), |data| data.extend_from_slice(text));
        let mut data = vec![9];
        assert!(!inbox.take(&mut data, NOW) && data.is_empty());
        assert!(!add(b"12345"));
        assert!(add(b"12") && add(b"3"));
        thread::scope(|scope| {
            let waits = scope.spawn(|| add(b"45"));
            assert!(inbox.take(&mut data, NOW));
            assert_eq!(data, b"123");
            assert!(waits.join().unwrap());
            assert!(inbox.take(&mut data, NOW));
            assert_eq!(data, b"45");
            assert!(add(b"6789"));
            let waits = scope.spawn(|| add(b"0"));
            inbox.close();
            assert!(!waits.join().unwrap());
        });
    }

    #[test]
    fn the_size_of_the_area_can_change() {
        let inbox = Inbox::new(4);
        let add = |text: &[u8]| inbox.add_within(text.len(), NOW, |data| data.extend(text));
        assert!(add(b"123") && !add(b"45"));
        inbox.set_limit(5);
        assert!(add(b"45") && !add(b"6"));
    }
}
