// SPDX-License-Identifier: QPL-1.0

//! The host thread that owns the machine.
//!
//! The CPUs run without a lock on the machine. Thus a function that needs the full machine, such
//! as a reset, goes to this thread as a job. The thread interrupts the CPUs, does the job, and
//! lets the CPUs continue. This takes some milliseconds.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use hh_machine::{Interrupter, Machine};

/// A function that needs the full machine.
type Job = Box<dyn FnOnce(&mut Machine) + Send>;

/// The connection to the host thread that owns the machine.
pub(crate) struct Engine {
    /// The thread ends when this sender does not exist.
    jobs: Mutex<Option<Sender<Job>>>,
    interrupter: Interrupter,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Engine {
    /// Starts the thread.
    ///
    /// - `machine`: the machine.
    pub(crate) fn start(machine: Machine) -> std::io::Result<Self> {
        let interrupter = machine.interrupter();
        let (sender, receiver) = channel();
        let thread = thread::Builder::new()
            .name("machine".to_owned())
            .spawn(move || serve(machine, &receiver))?;
        let (jobs, thread) = (Mutex::new(Some(sender)), Mutex::new(Some(thread)));
        Ok(Self { jobs, interrupter, thread })
    }

    /// Does a function with the machine, and waits for its result. The result is `None` if the
    /// thread ended. Do not call this from a CPU, because the CPU then waits for itself.
    ///
    /// - `job`: the function.
    pub(crate) fn with<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Machine) -> T + Send + 'static,
    ) -> Option<T> {
        let (sender, result) = channel();
        let job: Job = Box::new(move |machine| {
            // An error means that the caller does not exist anymore.
            let _ = sender.send(job(machine));
        });
        let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        jobs.send(job).ok()?;
        // The thread looks for jobs after each interrupt. Thus the sequence is important.
        self.interrupter.interrupt();
        drop(jobs);
        result.recv().ok()
    }

    /// Stops the CPUs, and waits until the thread ended.
    pub(crate) fn end(&self) {
        *self.jobs.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.interrupter.interrupt();
        let thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(Err(panic)) = thread.map(JoinHandle::join) {
            std::panic::resume_unwind(panic);
        }
    }
}

/// Runs the machine until the other end of the queue does not exist.
///
/// - `machine`: the machine.
/// - `jobs`: the queue of jobs.
fn serve(mut machine: Machine, jobs: &Receiver<Job>) {
    use std::sync::mpsc::TryRecvError;
    loop {
        match jobs.try_recv() {
            Ok(job) => job(&mut machine),
            Err(TryRecvError::Empty) => {
                machine.serve();
            }
            Err(TryRecvError::Disconnected) => return,
        }
    }
}
