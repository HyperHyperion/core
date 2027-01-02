// SPDX-License-Identifier: QPL-1.0
// SHARED.C     (c)Copyright Greg Smith, 2002-2012
// SHARED.H     (c)Copyright Greg Smith, 2002-2012
// Shared device support           (c)Copyright Greg Smith, 2002-2009
// Translated to Rust from shared.c and shared.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Disks that more than one emulator uses.
//!
//! One emulator has the files of the disk. Its [`DiskServer`] gives the disk to the other
//! emulators, which use a [`RemoteStore`] in place of a disk image. The messages agree with those
//! of Hyperion.
//!
//! A `SharedDisk` controls who can use the disk. All users have a `SharedStore`: the emulator
//! with the files, and each client of the server. Thus the same rules apply to all of them:
//!
//! - Only one user has the disk during a channel program. The others wait.
//! - A user can reserve the disk. Then the disk stays with this user after the channel program.
//! - When a user gets the disk, it also gets the numbers of the tracks that the others changed.
//!   It must read these tracks again.

mod client;
mod protocol;
mod server;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use super::{Changes, Compression, Geometry, SerialNumber, TrackStore};
pub use client::{DEFAULT_PORT, RemoteAddress, RemoteDisk, RemoteStore};
pub use server::{DiskDescription, DiskServer};

/// The number of a user of a shared disk. It is never zero.
type UserId = u16;

/// The user that has the files.
const LOCAL: UserId = UserId::MAX;
/// The largest number of users, without the one that has the files.
const MOST_CLIENTS: usize = 8;

/// A user of the disk.
struct User {
    id: UserId,
    /// The tracks that other users changed since the last channel program of this user.
    changes: Changes,
}

/// The state of a shared disk.
struct State {
    /// The disk image. It is `None` after the emulator removed the device.
    store: Option<Box<dyn TrackStore>>,
    /// The user that has the disk.
    owner: Option<UserId>,
    /// The owner runs a channel program.
    is_active: bool,
    /// The owner reserved the disk.
    is_reserved: bool,
    users: Vec<User>,
    /// The users that wait for the disk, in the sequence in which they get it.
    waiting: VecDeque<UserId>,
}

impl State {
    /// Returns the disk image.
    fn store(&mut self) -> io::Result<&mut dyn TrackStore> {
        match &mut self.store {
            Some(store) => Ok(&mut **store),
            None => Err(removed()),
        }
    }

    /// Records changes for all users other than one.
    ///
    /// - `author`: the user that knows the changes.
    /// - `changes`: the changes.
    fn record(&mut self, author: UserId, changes: &Changes) {
        for user in self.users.iter_mut().filter(|user| user.id != author) {
            user.changes.add(changes);
        }
    }

    /// Takes the disk from its owner, if the owner does not need it anymore.
    fn leave(&mut self) {
        if !self.is_active && !self.is_reserved {
            self.owner = None;
        }
    }
}

/// The error if the device does not exist anymore.
fn removed() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "the disk is not a part of the machine anymore")
}

/// A disk image that more than one user has.
struct SharedDisk {
    state: Mutex<State>,
    /// The disk is possibly available.
    available: Condvar,
}

impl SharedDisk {
    /// Shares a disk image. The result is for the emulator with the files. When it drops, the
    /// disk image closes, also if other users exist.
    ///
    /// - `store`: the disk image.
    fn share(store: Box<dyn TrackStore>) -> SharedStore {
        let (geometry, serial) = (store.geometry(), store.serial());
        let (file_count, compression) = (store.file_count(), store.compression());
        let state = State {
            store: Some(store),
            owner: None,
            is_active: false,
            is_reserved: false,
            users: vec![User { id: LOCAL, changes: Changes::default() }],
            waiting: VecDeque::new(),
        };
        let disk = Arc::new(Self { state: Mutex::new(state), available: Condvar::new() });
        SharedStore { disk, id: LOCAL, geometry, serial, file_count, compression }
    }

    /// Locks the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a user. The result is `None` if the number is in use, or if there are too many users.
    ///
    /// - `id`: the number that the user had before, or zero for a new number.
    fn join(self: &Arc<Self>, id: UserId) -> io::Result<UserId> {
        let mut state = self.lock();
        state.store()?;
        let is_free = |id: &UserId| *id != 0 && state.users.iter().all(|user| user.id != *id);
        let id = if id == 0 { (1..LOCAL).find(is_free) } else { Some(id).filter(is_free) };
        let id = id.ok_or_else(|| {
            io::Error::new(io::ErrorKind::AlreadyExists, "the system is already connected")
        })?;
        if state.users.len() > MOST_CLIENTS {
            return Err(io::Error::new(io::ErrorKind::QuotaExceeded, "too many systems"));
        }
        // A user that lost its connection can have old tracks.
        state.users.push(User { id, changes: Changes::All });
        Ok(id)
    }

    /// Returns true if a user can get the disk immediately.
    ///
    /// - `id`: the user.
    fn is_available(&self, id: UserId) -> bool {
        self.lock().owner.is_none_or(|owner| owner == id)
    }

    /// Returns true if a user has the disk.
    ///
    /// - `id`: the user.
    fn is_owner(&self, id: UserId) -> bool {
        self.lock().owner == Some(id)
    }

    /// Removes a user that does not have the disk. If the user waits for the disk, the wait ends
    /// with an error.
    ///
    /// - `id`: the user.
    fn dismiss(&self, id: UserId) {
        let mut state = self.lock();
        if state.owner != Some(id) {
            state.users.retain(|user| user.id != id);
            state.waiting.retain(|other| *other != id);
        }
        drop(state);
        self.available.notify_all();
    }
}

/// The access of one user to a shared disk.
struct SharedStore {
    disk: Arc<SharedDisk>,
    id: UserId,
    geometry: Geometry,
    serial: SerialNumber,
    file_count: usize,
    compression: Option<Compression>,
}

impl SharedStore {
    /// Changes the state of the disk, and tells this to the users that wait.
    ///
    /// - `change`: changes the state. It gets the disk image too.
    fn change(&self, change: impl FnOnce(&mut State) -> io::Result<()>) -> io::Result<()> {
        let mut state = self.disk.lock();
        let result = change(&mut state);
        state.leave();
        drop(state);
        self.disk.available.notify_all();
        result
    }
}

impl TrackStore for SharedStore {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn serial(&self) -> SerialNumber {
        self.serial
    }

    fn file_count(&self) -> usize {
        self.file_count
    }

    fn compression(&self) -> Option<Compression> {
        self.compression
    }

    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()> {
        self.disk.lock().store()?.read(track, image)
    }

    fn write(&mut self, track: u32, image: &[u8], changed: Range<usize>) -> io::Result<()> {
        let mut state = self.disk.lock();
        let result = state.store()?.write(track, image, changed);
        // An error can occur after the host changed a part of the track.
        state.record(self.id, &Changes::Tracks(vec![track]));
        result
    }

    fn close(&mut self) -> io::Result<()> {
        self.disk.lock().store()?.close()
    }

    /// Waits for the disk. The users get it in the sequence of their requests.
    fn begin(&mut self) -> io::Result<Changes> {
        let mut state = self.disk.lock();
        let has_disk = |state: &State| state.owner == Some(self.id);
        if !has_disk(&state) && (state.owner.is_some() || !state.waiting.is_empty()) {
            state.waiting.push_back(self.id);
            state = self
                .disk
                .available
                .wait_while(state, |state| {
                    state.waiting.contains(&self.id)
                        && (state.owner.is_some() || state.waiting.front() != Some(&self.id))
                })
                .unwrap_or_else(PoisonError::into_inner);
            // Without an entry, a different thread removed this user.
            if state.waiting.pop_front_if(|id| *id == self.id).is_none() {
                return Err(removed());
            }
        }
        if !state.users.iter().any(|user| user.id == self.id) {
            return Err(removed());
        }
        let result = state.store()?.begin();
        match &result {
            Ok(changes) => {
                // The disk image can be on a different emulator, which also has other users.
                state.record(0, changes);
                (state.owner, state.is_active) = (Some(self.id), true);
            }
            Err(_) => {
                state.record(0, &Changes::All);
                // If this user had the disk before, it loses it.
                if has_disk(&state) {
                    (state.is_active, state.is_reserved) = (false, false);
                    state.leave();
                }
                self.disk.available.notify_all();
            }
        }
        result?;
        let user = state.users.iter_mut().find(|user| user.id == self.id);
        Ok(user.map(|user| std::mem::take(&mut user.changes)).unwrap_or_default())
    }

    fn end(&mut self) -> io::Result<()> {
        if !self.disk.is_owner(self.id) {
            return Ok(());
        }
        self.change(|state| {
            state.is_active = false;
            state.store()?.end()
        })
    }

    fn reserve(&mut self) -> io::Result<()> {
        if !self.disk.is_owner(self.id) {
            return Ok(());
        }
        self.change(|state| {
            state.store()?.reserve()?;
            state.is_reserved = true;
            Ok(())
        })
    }

    fn release(&mut self) -> io::Result<()> {
        if !self.disk.is_owner(self.id) {
            return Ok(());
        }
        self.change(|state| {
            if std::mem::take(&mut state.is_reserved) { state.store()?.release() } else { Ok(()) }
        })
    }
}

impl Drop for SharedStore {
    /// Gives the disk to the other users. If this is the emulator with the files, the disk image
    /// closes.
    fn drop(&mut self) {
        // The other system possibly does not exist anymore.
        let _ = self.release();
        let _ = self.end();
        if self.id == LOCAL {
            let mut state = self.disk.lock();
            state.store = None;
            state.users.clear();
            state.waiting.clear();
        }
        self.disk.dismiss(self.id);
    }
}
