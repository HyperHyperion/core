// SPDX-License-Identifier: QPL-1.0

//! The tracks that wait until a thread compresses and writes them.
//!
//! The compression of a track takes longer than many channel programs. Thus a channel program
//! does not wait for it. If a program changes a track many times, the thread writes only the last
//! version.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// The largest number of tracks that can wait.
const MOST_TRACKS: usize = 64;

/// The image of a track, to its end.
pub(super) type Image = Arc<Vec<u8>>;

/// The contents of the queue.
#[derive(Default)]
struct State {
    waiting: BTreeMap<u32, Image>,
    /// The track that the thread writes at this time.
    active: Option<(u32, Image)>,
    /// The error of the last write operation. The thread stops until the control unit gets it.
    error: Option<io::Error>,
    /// The disk closes. The thread ends after the last track.
    is_closed: bool,
}

/// The tracks that wait.
#[derive(Default)]
pub(super) struct WriteQueue {
    state: Mutex<State>,
    /// The thread has work.
    has_work: Condvar,
    /// The thread completed a track.
    has_progress: Condvar,
}

impl WriteQueue {
    /// Locks the contents. A panic of a different thread cannot make them incorrect.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the last version of a track, if the thread did not write it yet.
    ///
    /// - `track`: the number of the track.
    pub(super) fn find(&self, track: u32) -> Option<Image> {
        let state = self.lock();
        let active = || state.active.as_ref().filter(|(number, _)| *number == track);
        state.waiting.get(&track).or_else(|| active().map(|(_, image)| image)).cloned()
    }

    /// Adds a track. If the queue is full, this function waits. It returns the error of a track
    /// before this one.
    ///
    /// - `track`: the number of the track.
    /// - `image`: the image of the track.
    pub(super) fn push(&self, track: u32, image: Vec<u8>) -> io::Result<()> {
        let mut state = self.lock();
        while state.waiting.len() >= MOST_TRACKS
            && !state.waiting.contains_key(&track)
            && state.error.is_none()
        {
            state = self.has_progress.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.waiting.insert(track, Arc::new(image));
        self.has_work.notify_all();
        state.error.take().map_or(Ok(()), Err)
    }

    /// Waits until the thread wrote all tracks, and ends the thread. It returns the error of the
    /// thread. Then some tracks are not in the file.
    pub(super) fn close(&self) -> io::Result<()> {
        let mut state = self.lock();
        // The thread tries again if there was an error.
        let _ = state.error.take();
        state.is_closed = true;
        self.has_work.notify_all();
        while state.error.is_none() && (!state.waiting.is_empty() || state.active.is_some()) {
            state = self.has_progress.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.error.take().map_or(Ok(()), Err)
    }

    /// Does the work of the thread: it writes the tracks until the disk closes.
    ///
    /// - `write`: writes one track.
    pub(super) fn run(&self, mut write: impl FnMut(u32, &[u8]) -> io::Result<()>) {
        let mut state = self.lock();
        loop {
            let next = if state.error.is_none() { state.waiting.pop_first() } else { None };
            let Some((track, image)) = next else {
                if state.is_closed {
                    return;
                }
                state = self.has_work.wait(state).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            state.active = Some((track, Arc::clone(&image)));
            drop(state);
            let result = write(track, &image);
            state = self.lock();
            state.active = None;
            if let Err(error) = result {
                state.error = Some(error);
                // The thread tries again later, unless there is a new version.
                state.waiting.entry(track).or_insert(image);
            }
            self.has_progress.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_writes_the_last_version() {
        let queue = WriteQueue::default();
        for version in 0..10 {
            queue.push(1, vec![version]).unwrap();
        }
        queue.push(0, vec![20]).unwrap();
        assert_eq!(queue.find(1).unwrap()[..], [9]);
        assert!(queue.find(2).is_none());
        let mut written = Vec::new();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                queue.run(|track, image| {
                    written.push((track, image.to_vec()));
                    Ok(())
                });
            });
            queue.close().unwrap();
        });
        assert_eq!(written, [(0, vec![20]), (1, vec![9])]);
    }

    #[test]
    fn a_track_stays_after_an_error() {
        let queue = WriteQueue::default();
        let mut failures = 2;
        let mut written = 0;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                queue.run(|_, _| {
                    if failures > 0 {
                        failures -= 1;
                        return Err(io::ErrorKind::StorageFull.into());
                    }
                    written += 1;
                    Ok(())
                });
            });
            queue.push(5, vec![1]).unwrap();
            let error = loop {
                // The error comes with one of the next tracks.
                if let Err(error) = queue.push(6, vec![2]) {
                    break error;
                }
                std::thread::yield_now();
            };
            assert_eq!(error.kind(), io::ErrorKind::StorageFull);
            assert_eq!(queue.find(5).unwrap()[..], [1]);
            // The last try of the thread can also fail. Then the caller gets that error.
            let _ = queue.close();
        });
        assert!(written <= 2);
    }
}
