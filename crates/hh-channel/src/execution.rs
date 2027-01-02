// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The execution of a channel program.

use crate::command::{CommandFlags, CommandWord, Direction, Program};
use crate::control_unit::{Command, ControlUnit};
use crate::status::{ChannelStatus, UnitStatus};
use crate::transfer::{Monitor, Moved, Suspension, Transfer};

/// The number of times that a device can ask for the same command again.
const MOST_RETRIES: u32 = 254;

/// The end of a channel program.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Completion {
    /// The address after the last command that the channel used.
    pub(crate) address: u32,
    pub(crate) unit: UnitStatus,
    pub(crate) channel: ChannelStatus,
    pub(crate) residual: u16,
    /// The direction of the data of the last command. It is `None` if there were no data.
    pub(crate) direction: Option<Direction>,
}

/// A channel program that runs.
struct Execution<'a> {
    program: Program<'a>,
    unit: &'a mut dyn ControlUnit,
    monitor: &'a dyn Monitor,
    /// The command code before the current command.
    previous: Option<u8>,
    /// The channel started the device.
    has_started: bool,
}

/// Runs a channel program until it ends, suspends itself or must stop. It returns `None` if the
/// program did not end.
///
/// - `program`: the channel program.
/// - `unit`: the control unit.
/// - `monitor`: the subchannel.
pub(crate) fn run(
    program: Program<'_>,
    unit: &mut dyn ControlUnit,
    monitor: &dyn Monitor,
) -> Option<Completion> {
    unit.begin();
    let mut execution = Execution { program, unit, monitor, previous: None, has_started: false };
    let completion = loop {
        if monitor.is_stopped() {
            break execution.halted();
        }
        match execution.command() {
            Step::Next => {}
            Step::Suspended => break None,
            Step::Ended(completion) => break Some(completion),
        }
    };
    unit.end();
    completion
}

/// The result of one command.
enum Step {
    /// The channel must do the next command.
    Next,
    /// The channel program suspended itself.
    Suspended,
    /// The channel program ended.
    Ended(Completion),
}

impl<'a> Execution<'a> {
    /// Ends the channel program because of the halt function. If the device has a status for this
    /// event, the next command gets it, and does not start.
    fn halted(&mut self) -> Option<Completion> {
        let unit = self.unit.halt_status()?;
        let word = self.program.fetch(false).ok()?;
        Some(Completion {
            address: self.program.next,
            unit,
            channel: ChannelStatus::default(),
            residual: word.count,
            direction: None,
        })
    }

    /// Does one command.
    fn command(&mut self) -> Step {
        let word = match self.program.fetch(false) {
            Ok(word) => word,
            Err(channel) => return self.fail(channel, 0),
        };
        if word.flags.contains(CommandFlags::SUSPEND) {
            self.monitor.suspend(Suspension {
                address: self.program.next,
                count: word.count,
                interrupts: word.flags.contains(CommandFlags::INTERRUPT),
            });
            return Step::Suspended;
        }
        let is_immediate = self.unit.is_immediate(word.code);
        let (unit, moved) = match self.transfer(word, is_immediate) {
            Ok(result) => result,
            Err(channel) => return self.fail(channel, word.count),
        };
        self.program = moved.program;
        self.previous = Some(word.code);
        let is_good = unit == UnitStatus::COMPLETE || unit == Self::SKIP_NEXT;
        if is_good && moved.status.is_empty() && moved.chains_command {
            if unit == Self::SKIP_NEXT {
                self.program.next = self.program.next.wrapping_add(8);
            }
            return Step::Next;
        }
        Step::Ended(Completion {
            address: self.program.next,
            unit,
            channel: moved.status,
            residual: moved.residual as u16,
            direction: (!is_immediate).then(|| Direction::of(word.code)),
        })
    }

    /// The device completed the command, and the channel must skip the next one.
    const SKIP_NEXT: UnitStatus = UnitStatus(UnitStatus::COMPLETE.0 | UnitStatus::MODIFIER.0);

    /// Ends the channel program because of an error before the device got the command.
    ///
    /// - `channel`: the error.
    /// - `count`: the count of the command.
    fn fail(&self, channel: ChannelStatus, count: u16) -> Step {
        let address = self.program.next;
        let unit = UnitStatus::default();
        Step::Ended(Completion { address, unit, channel, residual: count, direction: None })
    }

    /// Gives a command to the device. If the device asks for a retry, this function gives the
    /// same command to it again.
    ///
    /// - `word`: the command word.
    /// - `is_immediate`: the command does not move data.
    fn transfer(
        &mut self,
        word: CommandWord,
        is_immediate: bool,
    ) -> Result<(UnitStatus, Moved<'a>), ChannelStatus> {
        let command = Command {
            code: word.code,
            count: word.count,
            previous: self.previous,
            chains: word.flags.contains(CommandFlags::CHAIN_COMMAND),
        };
        let mut retries = 0;
        loop {
            let program = self.program.clone();
            let mut data = Transfer::new(program, self.monitor, word, is_immediate)?;
            if !self.has_started && !is_immediate {
                self.has_started = true;
                self.monitor.start(self.program.next);
            }
            let unit = self.unit.perform(&command, &mut data);
            if unit == UnitStatus::RETRY && retries < MOST_RETRIES && !self.monitor.is_stopped() {
                retries += 1;
                continue;
            }
            let is_rejected = !data.has_moved()
                && unit.contains(UnitStatus::UNIT_CHECK)
                && self.unit.sense().is_command_reject();
            return Ok((unit, if is_rejected { data.reject() } else { data.finish() }));
        }
    }
}
