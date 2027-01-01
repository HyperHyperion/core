// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The storage that one command word designates, directly or with a list of address words.

use crate::command::{CommandFlags, CommandWord, Direction, Program};
use crate::request::RequestFlags;
use crate::status::ChannelStatus;
use crate::view::View;

/// The last byte of a page, as an offset.
const PAGE_MASK: u64 = 0xFFF;

/// The form of an indirect address word.
#[derive(Clone, Copy)]
enum Form {
    /// 31-bit addresses. Each word is for 2K bytes.
    Short,
    /// 64-bit addresses. Each word is for a block of storage with this offset mask.
    Long { block_mask: u64 },
    /// A length, flags and a 64-bit address.
    Modified,
}

/// A list of indirect address words.
#[derive(Clone, Copy)]
pub(crate) struct List {
    form: Form,
    /// The address of the next word.
    next: u64,
    is_first: bool,
    /// The list has no more words.
    is_complete: bool,
}

/// Consecutive bytes that a command uses.
#[derive(Clone, Copy)]
pub(crate) struct Segment {
    /// The address of the next byte. For a read backward, the addresses after it are lower.
    address: u64,
    length: u64,
    /// The channel does not store the data.
    is_skipped: bool,
}

/// The storage of one command word.
#[derive(Clone, Copy)]
pub(crate) struct Area {
    /// The number of bytes that the command did not use.
    pub(crate) remaining: u32,
    segment: Segment,
    list: Option<List>,
}

impl Area {
    /// Examines the address of a command word, and makes its storage area.
    ///
    /// - `program`: the channel program.
    /// - `word`: the command word.
    /// - `direction`: the direction of the data.
    pub(crate) fn new(
        program: &Program<'_>,
        word: &CommandWord,
        direction: Direction,
    ) -> Result<Self, ChannelStatus> {
        let (address, length) = (u64::from(word.address), u64::from(word.count));
        // A write command ignores the skip flag.
        let is_skipped = word.flags.contains(CommandFlags::SKIP) && direction != Direction::Write;
        let segment = Segment { address, length, is_skipped };
        let mut area = Self { remaining: u32::from(word.count), segment, list: None };
        if length == 0 || is_skipped {
            return Ok(area);
        }
        let form = if word.flags.contains(CommandFlags::MODIFIED_INDIRECT) {
            Some((Form::Modified, 16))
        } else if !word.flags.contains(CommandFlags::INDIRECT) {
            None
        } else if program.has(RequestFlags::LONG_ADDRESSES) {
            let is_2k = program.has(RequestFlags::LONG_ADDRESSES_2K);
            Some((Form::Long { block_mask: if is_2k { 0x7FF } else { 0xFFF } }, 4))
        } else {
            Some((Form::Short, 4))
        };
        match form {
            Some((form, alignment)) => {
                if !address.is_multiple_of(alignment) {
                    return Err(ChannelStatus::PROGRAM_CHECK);
                }
                program.view.check(address)?;
                area.segment.length = 0;
                area.list = Some(List { form, next: address, is_first: true, is_complete: false });
            }
            None => {
                let (first, last) = match direction {
                    Direction::ReadBackward => (address.wrapping_sub(length - 1), address),
                    Direction::Read | Direction::Write => (address, address + length - 1),
                };
                if last > u64::from(program.highest_address()) {
                    return Err(ChannelStatus::PROGRAM_CHECK);
                }
                program.view.check(first).and_then(|()| program.view.check(last))?;
            }
        }
        Ok(area)
    }

    /// Returns the next consecutive bytes of the area, or `None` at its end. The address is
    /// that of the lowest byte, or `None` if the channel does not store the data.
    ///
    /// - `program`: the channel program.
    /// - `direction`: the direction of the data.
    /// - `limit`: the largest number of bytes to return.
    pub(crate) fn take(
        &mut self,
        program: &Program<'_>,
        direction: Direction,
        limit: usize,
    ) -> Result<Option<(Option<u64>, usize)>, ChannelStatus> {
        if self.remaining == 0 {
            return Ok(None);
        }
        if self.segment.length == 0
            && let Some(list) = &mut self.list
        {
            self.segment = list.fetch(program, direction, self.remaining)?;
        }
        let segment = &mut self.segment;
        let mut length = segment.length.min(u64::from(self.remaining)).min(limit as u64);
        let first = if direction == Direction::ReadBackward {
            // All bytes are in one block that a storage key controls. Thus, if the key does not
            // permit the access, the channel already stored all bytes after them.
            length = length.min((segment.address & 0x7FF) + 1);
            let first = segment.address.wrapping_sub(length - 1);
            segment.address = first.wrapping_sub(1);
            first
        } else {
            let first = segment.address;
            segment.address += length;
            first
        };
        segment.length -= length;
        self.remaining -= length as u32;
        Ok(Some(((!segment.is_skipped).then_some(first), length as usize)))
    }

    /// Returns bytes to the area after an error.
    ///
    /// - `count`: the number of bytes that the channel did not move.
    pub(crate) fn give_back(&mut self, count: usize) {
        self.remaining += count as u32;
    }
}

impl List {
    /// Fetches the next address word.
    ///
    /// - `program`: the channel program.
    /// - `direction`: the direction of the data.
    /// - `remaining`: the number of bytes that the command did not use.
    fn fetch(
        &mut self,
        program: &Program<'_>,
        direction: Direction,
        remaining: u32,
    ) -> Result<Segment, ChannelStatus> {
        let view = &program.view;
        // The list of a format-0 command must be in the first 16 megabytes.
        let must_be_low = !matches!(self.form, Form::Modified);
        if must_be_low && self.next > u64::from(program.highest_address()) {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        let (address, block_mask) = match self.form {
            Form::Short => {
                let word: u32 = view.fetch(self.next)?;
                if word >> 31 != 0 {
                    return Err(ChannelStatus::PROGRAM_CHECK);
                }
                self.next += 4;
                (u64::from(word), 0x7FF)
            }
            Form::Long { block_mask } => {
                let word: u64 = view.fetch(self.next)?;
                self.next += 8;
                (word, block_mask)
            }
            Form::Modified => return self.fetch_modified(view, direction, remaining),
        };
        view.check(address)?;
        // Only the first address can be in the middle of a block.
        let is_backward = direction == Direction::ReadBackward;
        let offset = if is_backward { !address & block_mask } else { address & block_mask };
        if offset != 0 && !self.is_first {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        self.is_first = false;
        Ok(Segment { address, length: block_mask + 1 - offset, is_skipped: false })
    }

    /// Fetches the next modified indirect address word. Its storage can be in one page only.
    ///
    /// - `view`: the access to storage.
    /// - `direction`: the direction of the data.
    /// - `remaining`: the number of bytes that the command did not use.
    fn fetch_modified(
        &mut self,
        view: &View<'_>,
        direction: Direction,
        remaining: u32,
    ) -> Result<Segment, ChannelStatus> {
        const LAST: u64 = 0x80_0000;
        const SKIP: u64 = 0x40_0000;
        const INTERRUPT: u64 = 0x20_0000;
        const RESERVED: u64 = !0xFF_FFFF;

        // The list itself can also be in one page only.
        let crosses_page = !self.is_first && self.next & PAGE_MASK == 0;
        if self.is_complete || crosses_page {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        let word: u128 = view.fetch(self.next)?;
        let (control, address) = ((word >> 64) as u64, word as u64);
        let length = control & 0xFFFF;
        if control & (RESERVED | INTERRUPT) != 0 || length == 0 || length > u64::from(remaining) {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        view.check(address)?;
        let is_skipped = control & SKIP != 0;
        let offset = match direction {
            Direction::ReadBackward => !address & PAGE_MASK,
            Direction::Read | Direction::Write => address & PAGE_MASK,
        };
        if !is_skipped && offset + length > PAGE_MASK + 1 {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        self.next += 16;
        self.is_first = false;
        self.is_complete = control & LAST != 0;
        Ok(Segment { address, length, is_skipped })
    }
}
