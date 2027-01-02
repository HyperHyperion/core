// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The path for the data of one command, between a device and main storage.
//!
//! Hyperion gives each device one buffer with all data of the command. This module moves the
//! data directly between the buffer of the device and main storage. Thus there is one copy
//! less, and a device does not know about data chains and indirect addresses.

use std::time::Duration;

use crate::area::Area;
use crate::command::{CommandFlags, CommandWord, Direction, Program};
use crate::queue::{ActiveQueues, QueueControl, QueueError, QueueStorage};
use crate::request::RequestFlags;
use crate::status::ChannelStatus;
use crate::view::Buffer;

/// The functions of the subchannel that a channel program needs while it runs.
pub(crate) trait Monitor {
    /// Records that the channel started the first command.
    ///
    /// - `address`: the address after the command.
    fn start(&self, address: u32);

    /// Suspends the channel program.
    ///
    /// - `suspension`: the command that has the suspend flag.
    fn suspend(&self, suspension: Suspension);

    /// Causes a program-controlled interruption.
    ///
    /// - `address`: the address after the command that asked for it.
    fn interrupt(&self, address: u32);

    /// Causes an interruption for the data queues of the device.
    ///
    /// - `class`: the interruption subclass, if the program does not have to test the
    ///   subchannel after the interruption.
    fn interrupt_for_queues(&self, class: Option<u8>);

    /// Changes the status bit that tells the program if the data queues are active.
    ///
    /// - `is_active`: the value.
    fn set_queues_active(&self, is_active: bool);

    /// Returns true if the channel program must stop.
    fn is_stopped(&self) -> bool;

    /// Waits until the channel program must stop, or until the time limit. It returns true if
    /// the channel program must stop.
    ///
    /// - `limit`: the time limit.
    fn wait_for_stop(&self, limit: Duration) -> bool;
}

/// The point at which a channel program suspends itself.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Suspension {
    /// The address after the command that has the suspend flag.
    pub(crate) address: u32,
    /// The count of this command.
    pub(crate) count: u16,
    /// The command also asks for an interruption.
    pub(crate) interrupts: bool,
}

/// The data of one command. A control unit moves the data with [`Transfer::put`] or
/// [`Transfer::take`], and can call them many times for one command.
pub struct Transfer<'a> {
    program: Program<'a>,
    monitor: &'a dyn Monitor,
    word: CommandWord,
    direction: Direction,
    is_immediate: bool,
    area: Area,
    status: ChannelStatus,
    has_moved: bool,
    /// The device has more data than the program has storage.
    is_short: bool,
}

/// The result of the data transfer of a command.
pub(crate) struct Moved<'a> {
    /// The position after the command.
    pub(crate) program: Program<'a>,
    pub(crate) status: ChannelStatus,
    /// The number of bytes that the command did not use.
    pub(crate) residual: u32,
    /// The channel must do the next command.
    pub(crate) chains_command: bool,
}

impl<'a> Transfer<'a> {
    /// Examines the storage of a command, and prepares the transfer.
    ///
    /// - `program`: the channel program, after the command word.
    /// - `monitor`: the subchannel.
    /// - `word`: the command word.
    /// - `is_immediate`: the command does not move data.
    pub(crate) fn new(
        program: Program<'a>,
        monitor: &'a dyn Monitor,
        mut word: CommandWord,
        is_immediate: bool,
    ) -> Result<Self, ChannelStatus> {
        if is_immediate {
            word.address = 0;
            word.flags.remove(CommandFlags::CHAIN_DATA);
        }
        let direction = Direction::of(word.code);
        let area = Area::new(&program, &word, direction)?;
        if word.flags.contains(CommandFlags::INTERRUPT) {
            monitor.interrupt(program.next);
        }
        Ok(Self {
            program,
            monitor,
            word,
            direction,
            is_immediate,
            area,
            status: ChannelStatus::default(),
            has_moved: false,
            is_short: false,
        })
    }

    /// Gives data of the device to the program. It returns false if the program does not have
    /// storage for all of them, or after an error.
    ///
    /// For a read backward, the first bytes to put are the last bytes of the record. The
    /// sequence of the bytes in `data` is the same as in the record.
    ///
    /// - `data`: the bytes.
    pub fn put(&mut self, data: &[u8]) -> bool {
        self.put_part(data) == data.len()
    }

    /// Gives data of the device to the program, and returns the number of bytes for which the
    /// program had storage. See [`Transfer::put`].
    ///
    /// - `data`: the bytes.
    pub fn put_part(&mut self, data: &[u8]) -> usize {
        self.transfer(Buffer::Store(data))
    }

    /// Gets data of the program for the device. It returns the number of bytes, which is less
    /// than the size of the buffer if the program does not have more data.
    ///
    /// - `data`: the buffer to fill.
    pub fn take(&mut self, data: &mut [u8]) -> usize {
        self.transfer(Buffer::Fetch(data))
    }

    /// Gets all data of the program for the device.
    ///
    /// - `limit`: the largest number of bytes. The command does not use the other bytes.
    pub fn take_all(&mut self, limit: usize) -> Vec<u8> {
        let mut data = Vec::new();
        while data.len() < limit {
            let start = data.len();
            // If the command word has no more bytes, one byte examines if the data chain has
            // another command word.
            let part = self.remaining().clamp(1, limit - start);
            data.resize(start + part, 0);
            let count = self.take(&mut data[start..]);
            data.truncate(start + count);
            if count < part {
                break;
            }
        }
        data
    }

    /// Moves data, and returns the number of bytes that it moved.
    ///
    /// - `data`: the buffer of the device.
    fn transfer(&mut self, mut data: Buffer<'_>) -> usize {
        let is_store = matches!(data, Buffer::Store(_));
        debug_assert_eq!(
            is_store,
            self.direction != Direction::Write,
            "the device uses `put` to read"
        );
        let length = data.len();
        let mut done = 0;
        while done < length {
            match self.step(&mut data, done) {
                Ok(0) => {
                    self.is_short |= is_store;
                    break;
                }
                Ok(count) => done += count,
                Err(status) => {
                    self.status |= status;
                    break;
                }
            }
        }
        done
    }

    /// Moves the next consecutive bytes, and returns their number. This is zero if the program
    /// has no more storage for the command.
    ///
    /// - `data`: the buffer of the device.
    /// - `done`: the number of bytes of the buffer that the channel already moved.
    fn step(&mut self, data: &mut Buffer<'_>, done: usize) -> Result<usize, ChannelStatus> {
        if !self.status.is_empty() {
            return Err(self.status);
        }
        let length = data.len();
        let found = match self.area.take(&self.program, self.direction, length - done)? {
            None if self.chain_data()? => {
                self.area.take(&self.program, self.direction, length - done)?
            }
            found => found,
        };
        let Some((address, count)) = found else { return Ok(0) };
        let part = match self.direction {
            Direction::ReadBackward => length - done - count..length - done,
            Direction::Read | Direction::Write => done..done + count,
        };
        if let Some(address) = address
            && let Err((moved, status)) = self.program.view.copy(address, data.part(part))
        {
            self.area.give_back(count - moved);
            self.status |= status;
            // The caller gets the error at the next step.
            return if moved == 0 { Err(status) } else { Ok(moved) };
        }
        self.has_moved = true;
        Ok(count)
    }

    /// Continues with the next command word of a data chain. It returns false if there is no
    /// other command word.
    fn chain_data(&mut self) -> Result<bool, ChannelStatus> {
        if !self.word.flags.contains(CommandFlags::CHAIN_DATA) {
            return Ok(false);
        }
        let word = self.program.fetch(true)?;
        self.area = Area::new(&self.program, &word, self.direction)?;
        self.word = word;
        if word.flags.contains(CommandFlags::INTERRUPT) {
            self.monitor.interrupt(self.program.next);
        }
        Ok(true)
    }

    /// Tells the channel that the command used all its bytes. A control unit uses this function
    /// for a command that ignores its data.
    pub fn ignore_rest(&mut self) {
        self.area.remaining = 0;
        self.word.flags.remove(CommandFlags::CHAIN_DATA);
    }

    /// Tells the channel that the device needs more data than the program has. The length of the
    /// command is then not correct. Most devices accept such a command.
    pub fn report_missing_data(&mut self) {
        self.is_short = true;
    }

    /// Returns the number of bytes of the current command word that the command did not use.
    pub fn remaining(&self) -> usize {
        self.area.remaining as usize
    }

    /// Returns true if the channel program has a command after this one. If the command word is part
    /// of a data chain, the answer is correct only after the command moved all its data.
    pub fn chains_command(&self) -> bool {
        self.word.flags.intersects(CommandFlags::CHAIN_DATA | CommandFlags::CHAIN_COMMAND)
    }

    /// Returns true if the program ended the operation. A control unit that waits must then end
    /// the command.
    pub fn is_stopped(&self) -> bool {
        self.monitor.is_stopped()
    }

    /// Waits for a time, or until the program ends the operation. It returns true if the
    /// program ended the operation.
    ///
    /// - `limit`: the time to wait.
    pub fn wait(&self, limit: Duration) -> bool {
        self.monitor.wait_for_stop(limit)
    }

    /// Returns main storage for the data queues. The address limit applies, but the access key of
    /// the channel program does not, because the queues have keys of their own.
    fn queue_storage(&self) -> QueueStorage<'a> {
        let view = &self.program.view;
        QueueStorage { storage: view.storage, addresses: view.addresses.clone() }
    }

    /// Gets the queue descriptor record of the program, which describes the data queues.
    ///
    /// - `control`: receives the queues.
    pub fn establish_queues(&mut self, control: &QueueControl) -> Result<(), QueueError> {
        /// The size of the record with the largest number of descriptors.
        const LONGEST_RECORD: usize = 0x1000;
        let record = self.take_all(LONGEST_RECORD);
        control.establish(&self.queue_storage(), &record)
    }

    /// Activates the data queues. The result is `None` if the program did not supply queues.
    ///
    /// - `control`: the connection between the CPUs and the device.
    pub fn activate_queues<'t>(&'t self, control: &'t QueueControl) -> Option<ActiveQueues<'t>> {
        ActiveQueues::new(control, self.monitor, self.queue_storage())
    }

    /// Returns true if the channel moved one or more bytes.
    pub(crate) fn has_moved(&self) -> bool {
        self.has_moved
    }

    /// Ends the transfer, and examines if the length was correct.
    pub(crate) fn finish(mut self) -> Moved<'a> {
        if self.status.is_empty()
            && self.area.remaining == 0
            && let Err(status) = self.chain_data()
        {
            self.status |= status;
        }
        let flags = self.word.flags;
        let chains_data = flags.contains(CommandFlags::CHAIN_DATA);
        let has_incorrect_length = self.area.remaining != 0 || self.is_short;
        // The channel ignores the length flag if the command chains data.
        let is_quiet = (flags.contains(CommandFlags::QUIET_LENGTH) && !chains_data)
            || (self.is_immediate && self.ignores_immediate_length());
        if self.status.is_empty() && has_incorrect_length && !is_quiet {
            self.status |= ChannelStatus::INCORRECT_LENGTH;
        }
        Moved {
            program: self.program,
            status: self.status,
            residual: self.area.remaining,
            chains_command: !chains_data && flags.contains(CommandFlags::CHAIN_COMMAND),
        }
    }

    /// Returns true if the count of an immediate command cannot cause an incorrect length.
    fn ignores_immediate_length(&self) -> bool {
        self.word.flags.contains(CommandFlags::CHAIN_COMMAND)
            || !self.program.has(RequestFlags::FORMAT_1)
            || self.program.has(RequestFlags::QUIET_LENGTH)
    }

    /// Ends the transfer after the device rejected the command.
    pub(crate) fn reject(mut self) -> Moved<'a> {
        self.ignore_rest();
        self.finish()
    }
}
