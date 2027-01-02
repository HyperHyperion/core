// SPDX-License-Identifier: QPL-1.0
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands that move the tape.

use hh_channel::{Transfer, UnitStatus};
use hh_devices::tape::{Item, LONGEST_BLOCK, Tape, TapeError};

use super::command as code;
use super::sense::Fault;
use super::{Done, TapeUnit, parameters};
use crate::device::lock;

/// The status for a tape mark.
const MARK: UnitStatus = UnitStatus(UnitStatus::COMPLETE.0 | UnitStatus::UNIT_EXCEPTION.0);

/// Returns the status for an item that the tape passed.
///
/// - `item`: the item.
fn passed(item: Item) -> UnitStatus {
    match item {
        Item::Block => UnitStatus::COMPLETE,
        Item::Mark => MARK,
    }
}

impl TapeUnit {
    /// Does a function with the tape in the drive.
    ///
    /// - `is_write`: the function writes.
    /// - `function`: the function.
    fn with_tape<T>(
        &mut self,
        is_write: bool,
        function: impl FnOnce(&mut Tape, &mut Vec<u8>) -> Result<T, TapeError>,
    ) -> Result<T, Fault> {
        let mut drive = lock(&self.drive);
        if let Some(display) = drive.display_mut() {
            display.move_tape();
        }
        if is_write && drive.is_protected() {
            return Err(Fault::Protected);
        }
        let tape = drive.tape_mut().ok_or(Fault::NoTape)?;
        function(tape, &mut self.buffer).map_err(|error| {
            drive.report(&error);
            Fault::of_tape(&error, is_write)
        })
    }

    /// Does a command that moves the tape.
    ///
    /// - `command`: the command code.
    /// - `data`: the data of the command.
    pub(super) fn move_tape(&mut self, command: u8, data: &mut Transfer<'_>) -> Done {
        let item = match command {
            code::READ | code::READ_FORWARD => self.with_tape(false, Tape::read)?,
            code::READ_BACKWARD | code::READ_PREVIOUS => {
                self.with_tape(false, Tape::read_backward)?
            }
            code::FORWARD_BLOCK => {
                return self.with_tape(false, |tape, _| tape.forward()).map(passed);
            }
            code::BACKWARD_BLOCK => {
                return self.with_tape(false, |tape, _| tape.backward()).map(passed);
            }
            code::FORWARD_FILE => {
                self.with_tape(false, |tape, _| tape.forward_file())?;
                return Ok(UnitStatus::COMPLETE);
            }
            _ => {
                self.with_tape(false, |tape, _| tape.backward_file())?;
                return Ok(UnitStatus::COMPLETE);
            }
        };
        if item == Item::Block {
            data.put(&self.buffer);
        }
        Ok(passed(item))
    }

    /// Writes a block.
    ///
    /// - `count`: the number of bytes in the first command word.
    /// - `data`: the data of the command.
    pub(super) fn write_block(&mut self, count: u16, data: &mut Transfer<'_>) -> Done {
        /// The number of bytes to get if the program has more data than the first command word.
        const MORE: usize = 0x1_0000;
        let (mut length, mut limit) = (0, usize::from(count).max(1));
        // A data chain can have more bytes than the first command word.
        loop {
            if self.buffer.len() < limit {
                self.buffer.resize(limit, 0);
            }
            length += data.take(&mut self.buffer[length..limit]);
            if length < limit || limit >= LONGEST_BLOCK {
                break;
            }
            limit = (limit + MORE).min(LONGEST_BLOCK);
        }
        if length == 0 {
            return Err(Fault::Command);
        }
        self.write_with(|tape, buffer| tape.write(Item::Block, &buffer[..length]))
    }

    /// Writes a tape mark.
    pub(super) fn write_mark(&mut self) -> Done {
        self.write_with(|tape, _| tape.write(Item::Mark, &[]))
    }

    /// Erases a small part of the tape. This has no effect on a tape file.
    pub(super) fn erase_gap(&mut self) -> Done {
        self.write_with(|_, _| Ok(()))
    }

    /// Erases the tape from the current position to its end.
    ///
    /// - `previous`: the command before this one, which must be the one that erases a gap.
    pub(super) fn erase_all(&mut self, previous: Option<u8>) -> Done {
        if previous != Some(code::ERASE_GAP) {
            return Err(Fault::Command);
        }
        self.write_with(|tape, _| tape.erase())
    }

    /// Does a function that writes, and returns the status. Near the end of the tape, the status
    /// contains a warning.
    ///
    /// - `function`: the function.
    fn write_with(
        &mut self,
        function: impl FnOnce(&mut Tape, &mut Vec<u8>) -> Result<(), TapeError>,
    ) -> Done {
        let writes_immediately = self.chain.writes_immediately;
        let is_near_end = self.with_tape(true, |tape, buffer| {
            function(tape, buffer)?;
            if writes_immediately {
                tape.synchronize()?;
            }
            Ok(tape.is_near_end())
        })?;
        Ok(if is_near_end { MARK } else { UnitStatus::COMPLETE })
    }

    /// Waits until the host has all data on its disk.
    pub(super) fn synchronize(&mut self) -> Done {
        let mut drive = lock(&self.drive);
        // A command that a drive without a tape also has can call this function.
        if let Some(Err(error)) = drive.tape_mut().map(Tape::synchronize) {
            drive.report(&error);
            return Err(Fault::of_tape(&error, true));
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Moves to the start of the tape.
    pub(super) fn rewind(&mut self) -> Done {
        self.with_tape(false, |tape, _| {
            tape.rewind();
            Ok(())
        })?;
        self.is_fenced = false;
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns the number of the block after the current position, in the format of the drive.
    pub(super) fn block_number(&self) -> [u8; 4] {
        /// The first byte on a drive that has 22 bits for the number.
        const SHORT: u32 = 0x0100_0000;
        let block = lock(&self.drive).tape().map_or(0, Tape::block);
        let number = match self.has_long_numbers() {
            true => block,
            false => SHORT | block & Self::SHORT_NUMBER,
        };
        number.to_be_bytes()
    }

    /// Moves to the position before a block.
    ///
    /// - `data`: the data of the command, which contain the number of the block.
    pub(super) fn locate(&mut self, data: &mut Transfer<'_>) -> Done {
        /// The bits for the format of the tape. They cannot be 1 together.
        const FORMAT: u32 = 0x00C0_0000;
        let mut block = u32::from_be_bytes(parameters(data)?);
        if !self.has_long_numbers() {
            if block & FORMAT == FORMAT {
                return Err(Fault::Command);
            }
            block &= Self::SHORT_NUMBER;
        }
        self.with_tape(false, |tape, _| tape.locate(block)).map_err(|_| {
            // The position of the tape is not the one that the program expects.
            self.is_fenced = true;
            Fault::NoBlock
        })?;
        Ok(UnitStatus::COMPLETE)
    }
}
