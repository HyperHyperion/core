// SPDX-License-Identifier: QPL-1.0

//! Statuses that a device gives to the program without a command.

use std::io;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use hh_channel::{DeviceLine, Outcome, UnitStatus};

/// The longest time in which an adapter tries to give a status to the program.
const LIMIT: Duration = Duration::from_secs(10);
/// The first and the longest time between two of these attempts.
const INTERVALS: (Duration, Duration) = (Duration::from_micros(10), Duration::from_millis(5));

/// Gives a status to the program when its device is idle. The function waits for this.
///
/// - `line`: the line of the device.
/// - `status`: the status.
/// - `is_necessary`: returns false if the status has no more effect.
pub(super) fn present(line: &DeviceLine, status: UnitStatus, is_necessary: impl Fn() -> bool) {
    let begin = Instant::now();
    let mut interval = INTERVALS.0;
    while is_necessary() && begin.elapsed() < LIMIT && line.present(status) == Outcome::Busy {
        thread::sleep(interval);
        interval = (interval * 2).min(INTERVALS.1);
    }
}

/// Asks the program to read. A thread does this, because the device can be busy for a long time.
/// The thread ends after the last copy of this object goes away.
#[derive(Clone)]
pub(super) struct Attention(Sender<()>);

impl Attention {
    /// Starts the thread.
    ///
    /// - `line`: the line of the device.
    /// - `has_data`: returns true if the program can read data. It must not contain a copy of the
    ///   new object.
    pub(super) fn new(
        line: &DeviceLine,
        has_data: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, requests) = mpsc::channel();
        let line = line.clone();
        thread::Builder::new().name("attention".to_owned()).spawn(move || {
            while requests.recv().is_ok() {
                // One status is sufficient for all requests until now.
                while requests.try_recv().is_ok() {}
                present(&line, UnitStatus::ATTENTION, &has_data);
            }
        })?;
        Ok(Self(sender))
    }

    /// Asks the program to read.
    pub(super) fn request(&self) {
        // The thread receives requests until it ends.
        let _ = self.0.send(());
    }
}
