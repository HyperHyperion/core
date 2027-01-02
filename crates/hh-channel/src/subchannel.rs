// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// IO.C         (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from channel.c and io.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The state of one subchannel, and the functions of the program for it.

mod system370;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError, Weak};
use std::time::Duration;

use crate::command::{Direction, Program};
use crate::control_unit::{ChannelPath, ControlUnit};
use crate::execution::{self, Completion};
use crate::interruption::{SubchannelId, Waiting};
use crate::path_control::{PathControl, PathFlags};
use crate::queue::QueueControl;
use crate::request::{Request, RequestFlags};
use crate::status::{ChannelStatus, PATH, Response, StatusFlags, StatusWord, UnitStatus};
use crate::subsystem::Shared;
use crate::transfer::{Monitor, Suspension};

pub use system370::Answer;

/// The result of a function that the program requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The subchannel accepted the function.
    Accepted,
    /// The program must first test the subchannel.
    StatusPending,
    /// The subchannel cannot do the function now.
    Busy,
    /// There is no device, or the subchannel is not enabled.
    NotOperational,
}

impl Outcome {
    /// Returns the condition code.
    pub fn condition_code(self) -> u8 {
        self as u8
    }
}

/// The position of a channel program in its life.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    /// There is no channel program.
    #[default]
    Idle,
    /// The channel program waits for a host thread.
    Queued,
    /// A host thread runs the channel program.
    Running,
    /// The channel program waits for the resume function.
    Suspended,
}

/// The data of a subchannel that can change.
#[derive(Debug)]
struct State {
    path: PathControl,
    request: Request,
    /// The status at the end of a channel program.
    response: Response,
    /// The status of a program-controlled interruption.
    controlled: StatusWord,
    /// The status that the device supplied without a request.
    attention: StatusWord,
    /// The class of an interruption for the data queues, if one is pending. It is independent of
    /// the status words.
    queue_class: Option<u8>,
    /// The connection to the data queues of the device.
    queues: Option<Arc<QueueControl>>,
    channel_path: ChannelPath,
    /// The device gives a status after the halt function.
    answers_halt: bool,
    /// A CPU accepted an interruption, and the program did not test the subchannel after it.
    needs_test: bool,
    phase: Phase,
    /// The number of the channel program. It also changes when the subchannel ends a channel
    /// program before the host thread does. Thus the thread sees that its result is too late.
    run: u64,
    /// The device must forget its state before it does the next channel program.
    must_reset_unit: bool,
}

impl State {
    /// Returns true if a status is pending.
    fn is_pending(&self) -> bool {
        [&self.response.status, &self.controlled, &self.attention]
            .iter()
            .any(|status| status.is_pending())
    }

    /// Returns the status word that the program gets first.
    fn first_status(&mut self) -> &mut StatusWord {
        if self.controlled.is_pending() {
            &mut self.controlled
        } else if !self.response.status.is_pending() && self.attention.is_pending() {
            &mut self.attention
        } else {
            &mut self.response.status
        }
    }

    /// Returns the flags of the main status word.
    fn flags(&mut self) -> &mut StatusFlags {
        &mut self.response.status.flags
    }

    /// Returns to the state without a channel program.
    fn stop(&mut self) {
        self.phase = Phase::Idle;
        self.run += 1;
    }

    /// Completes the halt function.
    fn complete_halt(&mut self) {
        self.stop();
        let flags = self.flags();
        flags.remove(StatusFlags::QUEUES_ACTIVE | StatusFlags::HALT_PENDING);
        flags.remove(StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE);
        *flags |= StatusFlags::HALT | StatusFlags::PENDING;
    }

    /// Completes the clear function.
    fn complete_clear(&mut self) {
        self.stop();
        self.forget_status();
        self.path.operational_paths = 0xFF;
        (self.path.last_path, self.path.failed_paths) = (0, 0);
        let flags = StatusFlags::CLEAR | StatusFlags::PENDING;
        self.response = Response::new(StatusWord { flags, ..StatusWord::default() });
    }

    /// Removes the status that the clear function removes.
    fn forget_status(&mut self) {
        self.controlled = StatusWord::default();
        self.attention = StatusWord::default();
        self.queue_class = None;
        self.response.status.flags.remove(StatusFlags::CONTROL);
        self.needs_test = false;
    }
}

/// The data of an interruption that a CPU accepted.
pub(crate) struct Accepted {
    /// The interruption parameter.
    pub(crate) parameter: u32,
    /// The interruption subclass, or the channel of S/370.
    pub(crate) class: u8,
    /// See [`Interruption::is_for_queues`](crate::Interruption::is_for_queues).
    pub(crate) is_for_queues: bool,
}

/// One subchannel, and the device that it has.
pub struct Subchannel {
    id: SubchannelId,
    shared: Arc<Shared>,
    state: Mutex<State>,
    /// The control unit. A thread that locks it must not hold the lock of `state`.
    unit: Mutex<Option<Box<dyn ControlUnit>>>,
    /// The number of the last channel program that must stop.
    stopped: AtomicU64,
    /// The value of `stopped` changed.
    stop_arrived: Condvar,
    /// The line of the device.
    line: Mutex<DeviceLine>,
}

/// The functions that the program can request.
impl Subchannel {
    /// Returns the name of the subchannel.
    pub fn id(&self) -> SubchannelId {
        self.id
    }

    /// Returns the number of the device.
    pub fn device(&self) -> u16 {
        self.lock().path.device
    }

    /// Returns true if the subchannel has a device.
    pub fn is_valid(&self) -> bool {
        self.lock().path.flags.contains(PathFlags::VALID)
    }

    /// Returns true if the program can use the subchannel.
    pub fn is_enabled(&self) -> bool {
        self.is_operational(&self.lock())
    }

    /// Returns the path management control word and the subchannel status word.
    pub fn store(&self) -> (PathControl, StatusWord) {
        let state = self.lock();
        let is_controlled = state.controlled.is_pending();
        (state.path, if is_controlled { state.controlled } else { state.response.status })
    }

    /// Returns the properties of the channel path that the control unit supplied.
    pub fn channel_path(&self) -> ChannelPath {
        self.lock().channel_path
    }

    /// Returns the connection to the data queues of the device, if the device has queues. The
    /// result does not depend on [`Subchannel::is_enabled`].
    pub fn queues(&self) -> Option<Arc<QueueControl>> {
        let state = self.lock();
        state.queues.clone().filter(|_| state.path.flags.contains(PathFlags::VALID))
    }

    /// Changes the path management control word.
    ///
    /// - `new`: the new word. Only the fields that the program can change have an effect.
    pub fn modify(&self, new: &PathControl) -> Outcome {
        let mut state = self.lock();
        if !state.path.flags.contains(PathFlags::VALID) {
            return Outcome::Accepted;
        }
        let flags = *state.flags();
        if flags.contains(StatusFlags::PENDING) && !flags.contains(StatusFlags::INTERMEDIATE) {
            return Outcome::StatusPending;
        }
        if state.phase != Phase::Idle || state.is_pending() {
            return Outcome::Busy;
        }
        state.path.modify(new);
        Outcome::Accepted
    }

    /// Starts a channel program. A different host thread runs it.
    ///
    /// - `request`: the operation request block.
    pub fn start(self: &Arc<Self>, request: &Request) -> Outcome {
        let mut state = self.lock();
        let has_paths = self.shared.mode().has_subchannels();
        if !self.is_operational(&state)
            || has_paths && request.paths() & state.path.available_paths == 0
        {
            return Outcome::NotOperational;
        }
        if state.is_pending() || state.needs_test {
            return Outcome::StatusPending;
        }
        if state.phase != Phase::Idle {
            return Outcome::Busy;
        }
        let status = StatusWord::new(request.flags);
        state.response.status = status;
        (state.controlled, state.attention) = (status, status);
        *state.flags() |= StatusFlags::START | StatusFlags::START_PENDING;
        state.path.parameter = request.parameter;
        if has_paths {
            state.path.logical_paths = request.paths();
        }
        (state.path.failed_paths, state.path.last_path) = (0, PATH);
        state.request = *request;
        self.count_program(&mut state);
        self.shared.started.fetch_add(1, Ordering::Relaxed);
        self.submit(&mut state, false);
        Outcome::Accepted
    }

    /// Continues a suspended channel program.
    pub fn resume(self: &Arc<Self>) -> Outcome {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Outcome::NotOperational;
        }
        if state.is_pending() {
            return Outcome::StatusPending;
        }
        if state.phase != Phase::Suspended {
            return Outcome::Busy;
        }
        state.path.failed_paths = 0;
        *state.flags() |= StatusFlags::RESUME_PENDING;
        self.count_program(&mut state);
        self.submit(&mut state, true);
        Outcome::Accepted
    }

    /// Counts the channel program in the measurement block. If this is not possible, the
    /// measurement of this subchannel ends.
    ///
    /// - `state`: the state of the subchannel.
    fn count_program(&self, state: &mut State) {
        let path = &mut state.path;
        if path.flags.contains(PathFlags::MEASUREMENT_BLOCK)
            && !self.shared.measurement.count(&self.shared.storage(), path.measurement_index)
        {
            path.flags.remove(PathFlags::MEASUREMENT_BLOCK);
        }
    }

    /// Ends the channel program at the next possible point.
    pub fn halt(&self) -> Outcome {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Outcome::NotOperational;
        }
        let flags = *state.flags();
        let has_ended = flags.intersects(StatusFlags::ENDED)
            || flags & StatusFlags::CONTROL == StatusFlags::PENDING;
        if (flags.contains(StatusFlags::PENDING) && has_ended) || state.attention.is_pending() {
            return Outcome::StatusPending;
        }
        if flags.intersects(StatusFlags::HALT_PENDING | StatusFlags::CLEAR_PENDING) {
            return Outcome::Busy;
        }
        if flags.contains(StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE | StatusFlags::PENDING) {
            state.flags().remove(StatusFlags::INTERMEDIATE | StatusFlags::PENDING);
        }
        // Only the host thread can ask the device for its status.
        let must_start = state.phase == Phase::Queued && state.answers_halt;
        if state.phase == Phase::Running || must_start {
            *state.flags() |= StatusFlags::HALT | StatusFlags::HALT_PENDING;
            self.signal_stop(&state);
        } else {
            state.complete_halt();
        }
        self.publish(&state);
        drop(state);
        self.line().reset();
        Outcome::Accepted
    }

    /// Ends the channel program at the next possible point, and removes all status.
    pub fn clear(&self) -> Outcome {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Outcome::NotOperational;
        }
        if state.phase == Phase::Running {
            state.forget_status();
            *state.flags() |= StatusFlags::CLEAR | StatusFlags::CLEAR_PENDING;
            self.signal_stop(&state);
        } else {
            state.complete_clear();
        }
        self.publish(&state);
        drop(state);
        self.line().reset();
        Outcome::Accepted
    }

    /// Removes a channel program that did not start. If it did start, the result is
    /// [`Outcome::Busy`].
    pub fn cancel(&self) -> Outcome {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Outcome::NotOperational;
        }
        if state.is_pending() {
            return Outcome::StatusPending;
        }
        if state.phase != Phase::Queued {
            return Outcome::Busy;
        }
        state.stop();
        let flags = state.flags();
        flags.remove(StatusFlags::RESUME_PENDING | StatusFlags::START | StatusFlags::START_PENDING);
        flags.remove(StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE | StatusFlags::SUSPENDED);
        Outcome::Accepted
    }

    /// Returns the status, and then clears it. The outcome is [`Outcome::StatusPending`] if no
    /// status was pending.
    pub fn test(&self) -> (Outcome, Option<Response>) {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return (Outcome::NotOperational, None);
        }
        let (was_pending, response) = self.take_status(&mut state);
        let outcome = if was_pending { Outcome::Accepted } else { Outcome::StatusPending };
        (outcome, Some(response))
    }

    /// Returns the status, and true if it was pending. It then clears the status.
    ///
    /// - `state`: the state.
    fn take_status(&self, state: &mut State) -> (bool, Response) {
        let is_main = !state.controlled.is_pending()
            && (state.response.status.is_pending() || !state.attention.is_pending());
        let mut response = state.response;
        if !is_main {
            response = Response::new(*state.first_status());
        }
        let was_pending = state.first_status().acknowledge();
        state.needs_test = false;
        self.publish(state);
        (was_pending, response)
    }
}

/// The functions of the channel subsystem and of the device.
impl Subchannel {
    /// Makes a subchannel without a device.
    ///
    /// - `id`: the name of the subchannel.
    /// - `shared`: the data that all subchannels share.
    pub(crate) fn new(id: SubchannelId, shared: Arc<Shared>) -> Arc<Self> {
        let state = State {
            path: PathControl::default(),
            request: Request::default(),
            response: Response::new(StatusWord::default()),
            controlled: StatusWord::default(),
            attention: StatusWord::default(),
            queue_class: None,
            queues: None,
            channel_path: ChannelPath::default(),
            answers_halt: false,
            needs_test: false,
            phase: Phase::Idle,
            run: 0,
            must_reset_unit: false,
        };
        Arc::new(Self {
            id,
            shared,
            state: Mutex::new(state),
            unit: Mutex::new(None),
            stopped: AtomicU64::new(0),
            stop_arrived: Condvar::new(),
            line: Mutex::default(),
        })
    }

    /// Gives a device to the subchannel, or removes the device. This function waits until the
    /// old device completed its command.
    ///
    /// - `device`: the device number and the control unit, or `None` to remove the device.
    pub(crate) fn set_unit(&self, device: Option<(u16, Box<dyn ControlUnit>)>) {
        // No channel program can start while the subchannel is not valid.
        self.lock().path.flags.remove(PathFlags::VALID);
        self.reset();
        let mut unit = self.unit.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((number, new)) = device else {
            *unit = None;
            return;
        };
        let (path, queues) = (new.channel_path(), new.queues());
        let answers_halt = new.halt_status().is_some();
        *unit = Some(new);
        let mut state = self.lock();
        state.path = PathControl::new(number, path, queues.is_some());
        (state.channel_path, state.queues) = (path, queues);
        state.answers_halt = answers_halt;
    }

    /// Exchanges the control unit, but keeps the state that the program sees. The operator thus
    /// puts a different medium into the device. The function returns `None`, and does not call
    /// `exchange`, if a channel program runs or if the program did not accept an interruption.
    ///
    /// - `exchange`: removes the old control unit and puts a new one in its place. No channel
    ///   program can use the device during this call.
    pub(crate) fn exchange_unit<T>(
        &self,
        exchange: impl FnOnce(&mut Option<Box<dyn ControlUnit>>) -> T,
    ) -> Option<T> {
        // A channel program holds the lock until it ends. If one starts after this line, it
        // waits for the lock.
        let mut unit = match self.unit.try_lock() {
            Ok(unit) => unit,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        {
            let state = self.lock();
            if state.phase != Phase::Idle || state.is_pending() {
                return None;
            }
        }
        Some(exchange(&mut unit))
    }

    /// Ends all functions, and sets the state to its initial value.
    pub(crate) fn reset(&self) {
        let mut state = self.lock();
        self.signal_stop(&state);
        state.stop();
        state.path.reset();
        state.forget_status();
        state.request = Request::default();
        state.response = Response::new(StatusWord::default());
        state.must_reset_unit = true;
        if let Some(queues) = &state.queues {
            queues.reset();
        }
        self.publish(&state);
        drop(state);
        self.line().reset();
    }

    /// Returns the line of the device.
    fn line(&self) -> DeviceLine {
        self.line.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Connects the line of a new device. It returns false if the line already has a different
    /// subchannel.
    ///
    /// - `line`: the line.
    pub(crate) fn connect(self: &Arc<Self>, line: &DeviceLine) -> bool {
        let is_new = line.connect(self);
        *self.line.lock().unwrap_or_else(PoisonError::into_inner) = line.clone();
        is_new
    }

    /// Returns true if the subchannel uses a channel path.
    ///
    /// - `identifier`: the identifier of the channel path.
    pub(crate) fn uses_path(&self, identifier: u8) -> bool {
        let path = self.lock().path;
        let paths = path.installed_paths & path.available_paths & path.operational_paths;
        let is_path = |index: usize| paths & 0x80 >> index != 0;
        path.path_identifiers
            .iter()
            .enumerate()
            .any(|(index, other)| *other == identifier && is_path(index))
    }

    /// Returns the identifier of the channel path, if a channel program runs.
    pub(crate) fn busy_path(&self) -> Option<u8> {
        let state = self.lock();
        (state.phase == Phase::Running).then_some(state.path.path_identifiers[0])
    }

    /// Records that a CPU accepted the interruption. The result is `None` if the program removed
    /// the status before the CPU could accept it.
    pub(crate) fn accept(&self) -> Option<Accepted> {
        let mut state = self.lock();
        let parameter = state.path.parameter;
        if let Some(class) = state.queue_class.take() {
            // The subchannel can also have a status.
            self.publish(&state);
            return Some(Accepted { parameter, class, is_for_queues: true });
        }
        if !state.is_pending() || state.needs_test {
            return None;
        }
        state.needs_test = true;
        Some(Accepted { parameter, class: self.class(&state), is_for_queues: false })
    }

    /// Gives a status of the device that is not the result of a command. If the subchannel
    /// cannot accept it now, the result is [`Outcome::Busy`].
    ///
    /// - `status`: the status.
    fn present(&self, status: UnitStatus) -> Outcome {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Outcome::NotOperational;
        }
        if state.phase != Phase::Idle || state.is_pending() {
            return Outcome::Busy;
        }
        let flags = StatusFlags::ALERT | StatusFlags::PENDING;
        state.attention = StatusWord { flags, unit: status, ..StatusWord::default() };
        self.publish(&state);
        Outcome::Accepted
    }

    /// Returns the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns true if the program can use the device. S/370 has no function to enable a
    /// subchannel.
    ///
    /// - `state`: the state.
    fn is_operational(&self, state: &State) -> bool {
        if self.shared.mode().has_subchannels() {
            state.path.is_enabled()
        } else {
            state.path.flags.contains(PathFlags::VALID)
        }
    }

    /// Returns the class of an interruption: the subclass, or the channel of S/370.
    ///
    /// - `state`: the state.
    fn class(&self, state: &State) -> u8 {
        if self.shared.mode().has_subchannels() {
            state.path.subclass()
        } else {
            (state.path.device >> 8).min(31) as u8
        }
    }

    /// Adds the subchannel to the queue of interruptions, or removes it.
    ///
    /// - `state`: the state.
    fn publish(&self, state: &State) {
        let for_status = (state.is_pending() && !state.needs_test).then(|| self.class(state));
        let class = state.queue_class.or(for_status);
        if let Some(class) = class.filter(|_| self.is_operational(state)) {
            let priority = state.request.priority;
            self.shared.add_interruption(Waiting { id: self.id, class, priority });
        } else {
            self.shared.interruptions.remove(self.id);
        }
    }

    /// Tells the host thread that the channel program must stop.
    ///
    /// - `state`: the state.
    fn signal_stop(&self, state: &State) {
        self.stopped.store(state.run, Ordering::Release);
        self.stop_arrived.notify_all();
    }

    /// Puts the channel program in the queue for the host threads.
    ///
    /// - `state`: the state.
    /// - `resumes`: the channel program was suspended. It has the higher priority.
    fn submit(self: &Arc<Self>, state: &mut State, resumes: bool) {
        state.stop();
        state.phase = Phase::Queued;
        let (subchannel, run) = (Arc::clone(self), state.run);
        let priority = u16::from(state.request.priority) << 1 | u16::from(resumes);
        self.shared.submit(priority, move || subchannel.run(run));
    }

    /// Runs the channel program. A host thread of the channel subsystem calls this function.
    ///
    /// - `run`: the number of the channel program.
    fn run(&self, run: u64) {
        let mut unit = self.unit.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(unit) = unit.as_deref_mut() else { return };
        let (request, path) = {
            let mut state = self.lock();
            if state.run != run {
                return;
            }
            state.phase = Phase::Running;
            if std::mem::take(&mut state.must_reset_unit) {
                unit.reset();
            }
            let flags = state.flags();
            flags.remove(StatusFlags::START_PENDING | StatusFlags::RESUME_PENDING);
            flags.remove(StatusFlags::SUSPENDED);
            *flags |= StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE;
            (state.request, state.path)
        };
        let storage = self.shared.storage();
        let program = Program::new(self.shared.view(&storage, &request, &path), &request);
        let monitor = RunningProgram { subchannel: self, request: &request, run };
        let completion = execution::run(program, unit, &monitor);
        let mut state = self.lock();
        if state.run != run || state.phase != Phase::Running {
            return;
        }
        let flags = *state.flags();
        if flags.contains(StatusFlags::CLEAR_PENDING) {
            state.complete_clear();
        } else if flags.contains(StatusFlags::HALT_PENDING)
            && (completion.is_none() || !state.answers_halt)
        {
            state.complete_halt();
        } else if let Some(completion) = completion {
            state.flags().remove(StatusFlags::HALT_PENDING);
            self.complete(&mut state, &completion, unit);
        }
        self.publish(&state);
    }

    /// Stores the result of a channel program.
    ///
    /// - `state`: the state.
    /// - `completion`: the result.
    /// - `unit`: the control unit.
    fn complete(&self, state: &mut State, completion: &Completion, unit: &mut dyn ControlUnit) {
        state.stop();
        let mut status = state.response.status;
        status.flags.remove(StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE);
        status.flags |= StatusFlags::PRIMARY | StatusFlags::SECONDARY | StatusFlags::PENDING;
        let Completion { address, unit: unit_status, channel, residual, direction } = *completion;
        if !channel.is_empty() || unit_status != UnitStatus::COMPLETE {
            status.flags |= StatusFlags::ALERT;
        }
        (status.address, status.count) = (address, residual);
        (status.unit, status.channel) = (unit_status, channel);
        state.response = Response::new(status);
        if channel.intersects(ChannelStatus::LOGOUT) {
            state.response.add_logout(match direction {
                None => 0,
                Some(Direction::Read) => 1,
                Some(Direction::Write) => 2,
                Some(Direction::ReadBackward) => 3,
            });
        }
        let has_sense = unit_status.contains(UnitStatus::UNIT_CHECK);
        if has_sense && state.path.options & PathControl::CONCURRENT_SENSE != 0 {
            state.response.add_sense(unit.sense().bytes());
            unit.sense().clear();
        }
    }
}

/// The connection of a channel program to its subchannel.
struct RunningProgram<'a> {
    subchannel: &'a Subchannel,
    request: &'a Request,
    /// The number of the channel program.
    run: u64,
}

impl RunningProgram<'_> {
    /// Changes the state of the subchannel, unless the channel program must stop.
    ///
    /// - `change`: the change.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.subchannel.lock();
        if !self.is_stopped() {
            change(&mut state);
            self.subchannel.publish(&state);
        }
    }
}

impl Monitor for RunningProgram<'_> {
    fn start(&self, address: u32) {
        if self.request.flags.contains(RequestFlags::INITIAL_STATUS) {
            self.change(|state| {
                let status = &mut state.response.status;
                status.address = address;
                status.flags |= StatusFlags::INITIAL_STATUS;
                status.flags |= StatusFlags::INTERMEDIATE | StatusFlags::PENDING;
            });
        }
    }

    fn suspend(&self, suspension: Suspension) {
        self.change(|state| {
            state.phase = Phase::Suspended;
            // The resume function fetches the same command again.
            state.request.program = suspension.address.wrapping_sub(8);
            let is_quiet = self.request.flags.contains(RequestFlags::QUIET_SUSPEND);
            let status = &mut state.response.status;
            status.flags.remove(StatusFlags::ACTIVE | StatusFlags::INTERMEDIATE);
            status.flags |= StatusFlags::SUSPENDED;
            status.address = suspension.address;
            status.count = suspension.count;
            status.unit = UnitStatus::default();
            status.channel = ChannelStatus::default();
            if suspension.interrupts {
                status.channel = ChannelStatus::PROGRAM_CONTROLLED;
                state.controlled.flags.remove(StatusFlags::PENDING);
            }
            if suspension.interrupts || !is_quiet {
                status.flags |= StatusFlags::INTERMEDIATE | StatusFlags::PENDING;
            }
        });
    }

    fn interrupt(&self, address: u32) {
        self.change(|state| {
            let options = RequestFlags::KEY | RequestFlags::FORMAT_1;
            state.controlled = StatusWord {
                flags: StatusFlags((self.request.flags & options).0)
                    | *state.flags() & StatusFlags::QUEUES_ACTIVE
                    | StatusFlags::START
                    | StatusFlags::ACTIVE
                    | StatusFlags::INTERMEDIATE
                    | StatusFlags::PENDING,
                address,
                channel: ChannelStatus::PROGRAM_CONTROLLED,
                ..StatusWord::default()
            };
        });
    }

    fn interrupt_for_queues(&self, class: Option<u8>) {
        match class {
            Some(class) => self.change(|state| state.queue_class = Some(class)),
            None => self.interrupt(0),
        }
    }

    fn set_queues_active(&self, is_active: bool) {
        self.change(|state| {
            state.flags().remove(StatusFlags::QUEUES_ACTIVE);
            if is_active {
                *state.flags() |= StatusFlags::QUEUES_ACTIVE;
            }
        });
    }

    fn is_stopped(&self) -> bool {
        self.subchannel.stopped.load(Ordering::Acquire) >= self.run
    }

    fn wait_for_stop(&self, limit: Duration) -> bool {
        let state = self.subchannel.lock();
        let wait =
            self.subchannel.stop_arrived.wait_timeout_while(state, limit, |_| !self.is_stopped());
        !wait.unwrap_or_else(PoisonError::into_inner).1.timed_out()
    }
}

/// A function that a line calls.
type Action = Box<dyn Fn() + Send + Sync>;

/// The parts of a line.
#[derive(Default)]
struct Line {
    subchannel: OnceLock<Weak<Subchannel>>,
    on_reset: OnceLock<Action>,
}

/// The connection of a device to its subchannel. The device uses it to ask for attention, and
/// the subchannel uses it to reset the device.
#[derive(Clone, Default)]
pub struct DeviceLine(Arc<Line>);

impl DeviceLine {
    /// Connects the line to a subchannel. It returns false if the line already has a different
    /// subchannel.
    ///
    /// - `subchannel`: the subchannel.
    fn connect(&self, subchannel: &Arc<Subchannel>) -> bool {
        let new = Arc::downgrade(subchannel);
        self.0.subchannel.get_or_init(|| new.clone()).ptr_eq(&new)
    }

    /// Returns the subchannel. It is `None` if the device is not part of the machine.
    pub fn subchannel(&self) -> Option<Arc<Subchannel>> {
        self.0.subchannel.get().and_then(Weak::upgrade)
    }

    /// Selects the function that the line calls when the program halts or clears the
    /// subchannel, and when the machine resets its channels. Most devices do not need this,
    /// because the channel tells a command that it must end.
    ///
    /// - `action`: the function. It can operate at the same time as a command. If it has a
    ///   reference to the line, the line never goes away.
    pub fn on_reset(&self, action: impl Fn() + Send + Sync + 'static) {
        // A second function is an error of the device that has no effect on the first one.
        let _ = self.0.on_reset.set(Box::new(action));
    }

    /// Resets the device. It returns false if the device does not need this.
    fn reset(&self) -> bool {
        self.0.on_reset.get().inspect(|action| action()).is_some()
    }

    /// Gives a status that is not the result of a command, such as [`UnitStatus::ATTENTION`],
    /// to the program. If the result is [`Outcome::Busy`], the device must try again later.
    ///
    /// - `status`: the status.
    pub fn present(&self, status: UnitStatus) -> Outcome {
        self.subchannel().map_or(Outcome::NotOperational, |subchannel| subchannel.present(status))
    }
}
