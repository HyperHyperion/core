// SPDX-License-Identifier: QPL-1.0

//! The data from the network that the program did not read yet.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The state that the threads share.
#[derive(Default)]
struct State {
    data: Vec<u8>,
    is_closed: bool,
}

/// An area that collects data of the network until the program reads them.
///
/// The area is one buffer in the format that the program gets. Thus each packet needs only one
/// copy, and no storage of its own.
pub struct Inbox {
    state: Mutex<State>,
    /// A notification tells that the state changed.
    changed: Condvar,
    limit: usize,
}

impl Inbox {
    /// Makes an empty area.
    ///
    /// - `limit`: the largest number of bytes.
    pub fn new(limit: usize) -> Self {
        Self { state: Mutex::default(), changed: Condvar::new(), limit }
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
        if length > self.limit {
            return false;
        }
        let mut state = self
            .changed
            .wait_while(self.state(), |state| {
                !state.is_closed && state.data.len() + length > self.limit
            })
            .unwrap_or_else(PoisonError::into_inner);
        if state.is_closed {
            return false;
        }
        append(&mut state.data);
        self.changed.notify_all();
        true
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
}
