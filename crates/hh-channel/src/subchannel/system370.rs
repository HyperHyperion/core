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

//! The functions of S/370 for a device, such as `START I/O`.

use std::sync::{Arc, TryLockError};

use super::{Outcome, Phase, State, Subchannel};
use crate::area::Area;
use crate::command::{CommandFlags, Direction, Program};
use crate::request::Request;
use crate::status::{StatusFlags, StatusWord, UnitStatus};

/// The answer of a device to an S/370 instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The device accepted the function, or it has nothing to do.
    Accepted,
    /// The program must get this status. The subchannel then does not have it.
    Status(StatusWord),
    /// The channel tells a device that runs a channel program to stop. Only the status bytes of
    /// the channel status word change: they become zero.
    Stopping,
    /// The device runs a channel program.
    Busy,
    /// There is no device.
    NotOperational,
}

impl Answer {
    /// Returns the condition code.
    pub fn condition_code(self) -> u8 {
        match self {
            Self::Accepted => 0,
            Self::Status(_) | Self::Stopping => 1,
            Self::Busy => 2,
            Self::NotOperational => 3,
        }
    }
}

impl State {
    /// Returns true if a channel program runs or waits for a host thread.
    fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Queued | Phase::Running)
    }
}

impl Subchannel {
    /// Starts a channel program. If a status is pending, the program gets it, and the function
    /// does not start the channel program.
    ///
    /// - `request`: the key and the address of the channel program.
    /// - `examines_first`: the function examines the first command before it returns. An error
    ///   is then in the answer, and it causes no interruption.
    pub fn start_io(self: &Arc<Self>, request: &Request, examines_first: bool) -> Answer {
        let answer = self.test_io();
        if answer != Answer::Accepted {
            return answer;
        }
        if examines_first && let Err(status) = self.examine_first(request) {
            return Answer::Status(status);
        }
        self.start(request).into()
    }

    /// Continues a suspended channel program. If a status is pending, the program gets it.
    pub fn resume_io(self: &Arc<Self>) -> Answer {
        match self.test_io() {
            Answer::Accepted => self.resume().into(),
            answer => answer,
        }
    }

    /// Returns the status if it is pending, and clears it.
    pub fn test_io(&self) -> Answer {
        let mut state = self.lock();
        if !self.is_operational(&state) {
            return Answer::NotOperational;
        }
        if state.is_running() {
            return Answer::Busy;
        }
        match self.take_status(&mut state) {
            (true, response) => Answer::Status(response.status),
            (false, _) => Answer::Accepted,
        }
    }

    /// Ends the channel program at the next possible point. If the device does not run a channel
    /// program, the program gets the last status.
    pub fn halt_io(&self) -> Answer {
        {
            let state = self.lock();
            if !self.is_operational(&state) {
                return Answer::NotOperational;
            }
            if !state.is_running() {
                let is_pending = state.is_pending();
                let status = state.response.status;
                let has_status = state.answers_halt;
                drop(state);
                // Some devices must always know about the halt function. But if a device gives a
                // status after it, the function has no effect now.
                return if self.line().reset() && !has_status {
                    Answer::Stopping
                } else if is_pending {
                    Answer::Accepted
                } else {
                    Answer::Status(status)
                };
            }
        }
        // If the channel program ended a moment ago, the halt function has no effect.
        self.halt();
        Answer::Stopping
    }

    /// Returns true if a status is pending.
    pub fn has_status(&self) -> bool {
        self.lock().is_pending()
    }

    /// Examines the first command of a channel program. An error contains the status for the
    /// program.
    ///
    /// - `request`: the key and the address of the channel program.
    fn examine_first(&self, request: &Request) -> Result<(), StatusWord> {
        let path = self.lock().path;
        let storage = self.shared.storage();
        let mut program = Program::new(self.shared.view(&storage, request, &path), request);
        let result = program.fetch(false).and_then(|word| {
            // The address of a command without data has no function. If a host thread uses the
            // device, this is not known. The host thread then finds an error.
            let has_no_data = match self.unit.try_lock() {
                Ok(unit) => unit.as_ref().is_none_or(|unit| unit.is_immediate(word.code)),
                Err(TryLockError::Poisoned(_) | TryLockError::WouldBlock) => true,
            };
            if has_no_data || word.flags.contains(CommandFlags::SUSPEND) {
                return Ok(());
            }
            Area::new(&program, &word, Direction::of(word.code)).map(|_| ())
        });
        result.map_err(|channel| StatusWord {
            flags: StatusFlags(request.flags.0) & StatusFlags::REQUEST,
            address: program.next,
            unit: UnitStatus::default(),
            channel,
            count: 0,
        })
    }
}

impl From<Outcome> for Answer {
    /// Changes the result of a function for a subchannel without a pending status.
    ///
    /// - `outcome`: the result.
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Accepted => Self::Accepted,
            // The status became pending a moment ago. The program must try again.
            Outcome::StatusPending | Outcome::Busy => Self::Busy,
            Outcome::NotOperational => Self::NotOperational,
        }
    }
}
