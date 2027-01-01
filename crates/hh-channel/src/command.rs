// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Channel commands, and the channel program that contains them.

use crate::flags::flags;
use crate::request::{Request, RequestFlags};
use crate::status::ChannelStatus;
use crate::view::View;

flags! {
    /// The flags of a channel command.
    pub struct CommandFlags(u8) {
        /// The next command supplies more storage for the data of this command.
        CHAIN_DATA = 0x80;
        /// The channel does the next command after this one.
        CHAIN_COMMAND = 0x40;
        /// An incorrect length is not an error.
        QUIET_LENGTH = 0x20;
        /// The channel does not store the data.
        SKIP = 0x10;
        /// The channel causes an interruption when it starts this command.
        INTERRUPT = 0x08;
        /// The address is that of a list of indirect address words.
        INDIRECT = 0x04;
        /// The channel program suspends itself before this command.
        SUSPEND = 0x02;
        /// The address is that of a list of modified indirect address words.
        MODIFIED_INDIRECT = 0x01;
    }
}

/// The direction in which a command moves data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// From storage to the device.
    Write,
    /// From the device to storage.
    Read,
    /// From the device to storage, from the last byte to the first.
    ReadBackward,
}

impl Direction {
    /// Returns the direction for a command code.
    ///
    /// - `code`: the command code.
    pub fn of(code: u8) -> Self {
        if code & 1 != 0 {
            Self::Write
        } else if code & 0x0F == 0x0C {
            Self::ReadBackward
        } else {
            Self::Read
        }
    }
}

/// One channel command word.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CommandWord {
    pub(crate) code: u8,
    pub(crate) flags: CommandFlags,
    pub(crate) count: u16,
    pub(crate) address: u32,
}

/// The command code of `TRANSFER IN CHANNEL`.
const TRANSFER: u8 = 0x08;
/// The number of bytes in a command word.
const SIZE: u32 = 8;
/// The number of transfers to a lower address that the channel permits while the program does
/// no read or write command. More transfers show that the program is a loop.
const MOST_TRANSFERS_BACK: u16 = 255;

/// The channel program, and the position of the channel in it.
#[derive(Clone)]
pub(crate) struct Program<'a> {
    pub(crate) view: View<'a>,
    options: RequestFlags,
    /// The address of the next command word.
    pub(crate) next: u32,
    transfers_back: u16,
}

impl<'a> Program<'a> {
    /// Makes the position before the first command.
    ///
    /// - `view`: the access to storage.
    /// - `request`: the operation request block.
    pub(crate) fn new(view: View<'a>, request: &Request) -> Self {
        Self { view, options: request.flags, next: request.program, transfers_back: 0 }
    }

    /// Returns true if the program selected an option.
    ///
    /// - `option`: the option.
    pub(crate) fn has(&self, option: RequestFlags) -> bool {
        self.options.contains(option)
    }

    /// Returns the largest address that a command word can contain.
    pub(crate) fn highest_address(&self) -> u32 {
        if self.has(RequestFlags::FORMAT_1) { 0x7FFF_FFFF } else { 0x00FF_FFFF }
    }

    /// Fetches the next command word and does the transfers before it. After an error, `next`
    /// is the address to put in the subchannel status word.
    ///
    /// - `is_data_chained`: the command word continues the data of the command before it.
    pub(crate) fn fetch(&mut self, is_data_chained: bool) -> Result<CommandWord, ChannelStatus> {
        let mut after_transfer = None;
        loop {
            let fetched = self.view.fetch::<u64>(u64::from(self.next));
            self.next = self.next.wrapping_add(SIZE);
            let word = match fetched {
                Ok(word) => self.decode(word.to_be_bytes()),
                Err(status) => {
                    // If a transfer has an incorrect address, the error is in the transfer.
                    if let (Some(after), ChannelStatus::PROGRAM_CHECK) = (after_transfer, status) {
                        self.next = after;
                    }
                    return Err(status);
                }
            };
            if !self.is_transfer(&word) {
                self.check(&word, is_data_chained)?;
                return Ok(word);
            }
            self.check_transfer(&word, after_transfer.is_some())?;
            after_transfer = Some(self.next);
            self.transfers_back =
                if word.address < self.next { self.transfers_back + 1 } else { 0 };
            self.next = word.address;
        }
    }

    /// Splits a command word into its fields.
    ///
    /// - `bytes`: the command word.
    fn decode(&self, bytes: [u8; SIZE as usize]) -> CommandWord {
        let [b0, b1, b2, b3, b4, b5, b6, b7] = bytes;
        let (flags, count, address) = if self.has(RequestFlags::FORMAT_1) {
            (b1, [b2, b3], [b4, b5, b6, b7])
        } else {
            (b4, [b6, b7], [0, b1, b2, b3])
        };
        CommandWord {
            code: b0,
            flags: CommandFlags(flags),
            count: u16::from_be_bytes(count),
            address: u32::from_be_bytes(address),
        }
    }

    /// Returns true if the command is `TRANSFER IN CHANNEL`. Format 0 ignores the first four
    /// bits of its code.
    ///
    /// - `word`: the command word.
    fn is_transfer(&self, word: &CommandWord) -> bool {
        let significant = if self.has(RequestFlags::FORMAT_1) { 0xFF } else { 0x0F };
        word.code & significant == TRANSFER
    }

    /// Examines a transfer.
    ///
    /// - `word`: the command word.
    /// - `follows_transfer`: the command before it was also a transfer.
    fn check_transfer(
        &self,
        word: &CommandWord,
        follows_transfer: bool,
    ) -> Result<(), ChannelStatus> {
        let has_fields = !word.flags.is_empty() || word.count != 0;
        let is_invalid = follows_transfer
            || !word.address.is_multiple_of(4)
            || (self.has(RequestFlags::FORMAT_1) && has_fields)
            || self.transfers_back > MOST_TRANSFERS_BACK;
        if is_invalid { Err(ChannelStatus::PROGRAM_CHECK) } else { Ok(()) }
    }

    /// Examines a command word that is not a transfer.
    ///
    /// - `word`: the command word.
    /// - `is_data_chained`: see [`Program::fetch`].
    fn check(&mut self, word: &CommandWord, is_data_chained: bool) -> Result<(), ChannelStatus> {
        let CommandWord { code, flags, count, .. } = *word;
        let (low_bits, low_digit) = (code & 3, code & 0x0F);
        if matches!(low_bits, 1 | 2) || low_digit == 0x0C {
            self.transfers_back = 0;
        }
        // The channel ignores the code of a command word that continues the data.
        let has_valid_code = is_data_chained || low_bits != 0 || matches!(low_digit, 4 | 0x0C);
        let chains_data = flags.contains(CommandFlags::CHAIN_DATA);
        let suspends = flags.contains(CommandFlags::SUSPEND);
        let is_indirect = flags.intersects(CommandFlags::SKIP | CommandFlags::INDIRECT);
        let is_invalid = !has_valid_code
            || (count == 0 && (is_data_chained || chains_data))
            || (suspends && (chains_data || is_data_chained || !self.has(RequestFlags::SUSPEND)))
            || (flags.contains(CommandFlags::MODIFIED_INDIRECT)
                && (is_indirect || !self.has(RequestFlags::MODIFIED_ADDRESSES)));
        if is_invalid { Err(ChannelStatus::PROGRAM_CHECK) } else { Ok(()) }
    }
}
