// SPDX-License-Identifier: QPL-1.0
// QDIO.C       (C) Copyright Jan Jaeger, 2003-2012
//              (C) Copyright Harold Grovesteen, 2011
// QDIO.H       (C) Copyright Jan Jaeger,   2010-2012
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// Translated to Rust from qdio.c, qdio.h and qeth.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Data queues, with which a device and the program exchange data without channel programs.
//!
//! The program supplies the queues with one channel command and activates them with another
//! one. The second command continues until the program halts the device. During this time, the
//! device and the program change the states of the buffers in main storage. A CPU can also
//! signal the device directly.
//!
//! - [`QueueControl`] is the connection between the CPUs and the device.
//! - [`ActiveQueues`] is the access of the device to the queues during the second command.

mod active;
mod layout;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hh_storage::MainStorage;

pub use active::{ActiveQueues, InputBuffer, OutputBuffer};
pub use layout::QueueError;
pub(crate) use layout::QueueStorage;
use layout::{BUFFERS, Place, Queues, state};

/// The bytes that the device changes when it causes an interruption, and the class of the
/// interruption. If the program supplies them, it does not have to test the subchannel.
#[derive(Clone, Copy, Debug)]
pub struct Indicators {
    /// The address of the byte that all devices change.
    pub summary: u64,
    /// The access key for this byte, in the high four bits.
    pub summary_key: u8,
    /// The address of the byte that only this device changes.
    pub device: u64,
    /// The access key for this byte, in the high four bits.
    pub device_key: u8,
    /// The interruption subclass.
    pub class: u8,
}

impl Indicators {
    /// Returns the places of the two bytes.
    fn places(&self) -> [Place; 2] {
        [Place::new(self.device, self.device_key), Place::new(self.summary, self.summary_key)]
    }
}

/// The result of an operation on the states of consecutive buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateChange {
    /// The position of the next buffer.
    pub next: u32,
    /// The number of buffers that the operation did not use.
    pub remaining: u32,
    /// The state of the last buffer that the operation examined.
    pub state: u8,
}

impl StateChange {
    /// Returns true if the device owns the last buffer that the operation examined.
    pub fn is_owned_by_device(&self) -> bool {
        self.state & state::OWNED_BY_DEVICE != 0
    }
}

/// The parts of the control that change.
#[derive(Debug, Default)]
struct State {
    queues: Option<Arc<Queues>>,
    indicators: Option<Indicators>,
    /// A CPU or the network called the device, and the device did not see this yet.
    is_called: bool,
}

/// The connection between the CPUs and a device with data queues. The CPUs use it at the same
/// time as the device.
#[derive(Debug)]
pub struct QueueControl {
    /// The largest number of input queues that the device has.
    pub inputs: u8,
    /// The largest number of output queues that the device has.
    pub outputs: u8,
    state: Mutex<State>,
    called: Condvar,
    is_active: AtomicBool,
}

impl QueueControl {
    /// Makes a control without queues.
    ///
    /// - `inputs`: the largest number of input queues.
    /// - `outputs`: the largest number of output queues.
    pub fn new(inputs: u8, outputs: u8) -> Self {
        Self {
            inputs,
            outputs,
            state: Mutex::default(),
            called: Condvar::new(),
            is_active: AtomicBool::new(false),
        }
    }

    /// Locks the state.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns true if the device uses the queues now.
    pub fn is_active(&self) -> bool {
        self.is_active.load(Ordering::Acquire)
    }

    /// Tells the device to examine its queues and its other sources of data. If the device
    /// does not wait, it does this at its next call of [`ActiveQueues::wait`].
    pub fn call(&self) {
        self.state().is_called = true;
        self.called.notify_all();
    }

    /// Waits until a different thread calls the device. It returns false at the time limit.
    ///
    /// - `limit`: the time limit.
    fn wait(&self, limit: Duration) -> bool {
        let wait = self.called.wait_timeout_while(self.state(), limit, |state| !state.is_called);
        let (mut state, _) = wait.unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut state.is_called)
    }

    /// Selects how the device causes interruptions.
    ///
    /// - `storage`: main storage.
    /// - `indicators`: the bytes that the device changes. With `None`, the device causes a
    ///   program-controlled interruption.
    pub fn set_indicators(
        &self,
        storage: &MainStorage,
        indicators: Option<Indicators>,
    ) -> Result<(), QueueError> {
        let mut state = self.state();
        state.indicators = None;
        if let Some(indicators) = &indicators {
            let storage = QueueStorage { storage, addresses: 0..storage.size() };
            for place in indicators.places() {
                storage.permit(place, 1, true)?;
            }
        }
        state.indicators = indicators;
        Ok(())
    }

    /// Reads the queue descriptor record.
    ///
    /// - `storage`: main storage.
    /// - `record`: the record.
    pub(crate) fn establish(
        &self,
        storage: &QueueStorage<'_>,
        record: &[u8],
    ) -> Result<(), QueueError> {
        self.state().queues = None;
        let queues = Queues::read(storage, record)?;
        self.state().queues = Some(Arc::new(queues));
        Ok(())
    }

    /// Forgets the queues and the indicators.
    pub(crate) fn reset(&self) {
        *self.state() = State::default();
    }

    /// Calls a function with the queue that a CPU selects. The result is `None` if the queue or
    /// the buffer does not exist.
    ///
    /// - `queue`: the position of the queue. The output queues are after the input queues.
    /// - `buffer`: the position of the buffer.
    /// - `function`: the function. It gets the queue and the position.
    fn with_queue<T>(
        &self,
        queue: u32,
        buffer: u32,
        function: impl FnOnce(&layout::Queue, usize) -> T,
    ) -> Option<T> {
        let queues = self.state().queues.clone()?;
        let (queue, buffer) = (queues.get(queue as usize)?, buffer as usize);
        (buffer < BUFFERS).then(|| function(queue, buffer))
    }

    /// Changes the states of consecutive buffers that have the same state. It stops at the
    /// first buffer with a different state, and does not change buffers of the device. The
    /// result is `None` if the queue or the buffer does not exist.
    ///
    /// - `storage`: main storage.
    /// - `queue`: the position of the queue. The output queues are after the input queues.
    /// - `first`: the position of the first buffer. The first buffer follows the last one.
    /// - `count`: the largest number of buffers.
    /// - `new`: the new state.
    pub fn set_states(
        &self,
        storage: &MainStorage,
        queue: u32,
        first: u32,
        count: u32,
        new: u8,
    ) -> Option<StateChange> {
        self.with_queue(queue, first, |queue, first| {
            let (mut at, mut remaining) = (first, count);
            let old = queue.state(storage, at);
            let mut state = old;
            while remaining > 0 && state == old && state & state::OWNED_BY_DEVICE == 0 {
                queue.set_state(storage, at, new);
                at = (at + 1) % BUFFERS;
                remaining -= 1;
                if remaining > 0 {
                    state = queue.state(storage, at);
                }
            }
            StateChange { next: at as u32, remaining, state }
        })
    }

    /// Returns the state of a buffer, and counts the consecutive buffers that have this state.
    /// The result is `None` if the queue or the buffer does not exist.
    ///
    /// - `storage`: main storage.
    /// - `queue`: the position of the queue. The output queues are after the input queues.
    /// - `first`: the position of the first buffer. The first buffer follows the last one.
    /// - `count`: the largest number of buffers.
    pub fn states(
        &self,
        storage: &MainStorage,
        queue: u32,
        first: u32,
        count: u32,
    ) -> Option<StateChange> {
        self.with_queue(queue, first, |queue, first| {
            let state = queue.state(storage, first);
            let positions = (0..count as usize).map(|index| (first + index) % BUFFERS);
            let equal = positions.take_while(|&at| queue.state(storage, at) == state).count();
            let next = ((first + equal) % BUFFERS) as u32;
            StateChange { next, remaining: count - equal as u32, state }
        })
    }
}
