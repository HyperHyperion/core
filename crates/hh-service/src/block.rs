// SPDX-License-Identifier: QPL-1.0
// SERVICE.H    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from service.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control block that the operating system and the service processor share.

use hh_storage::{Addressing, MainStorage};

use crate::PAGE;
use crate::event::{EVENT_HEADER, EventKind};

/// The size of the header of the block.
pub(crate) const HEADER: usize = 8;
/// The place of the flags: bit 0 requests a function without an interruption.
const FLAGS: usize = 2;
/// The place of the type: bit 0 tells that the response can make the block shorter.
const TYPE: usize = 5;
/// The place of the response.
const RESPONSE: usize = 6;
/// The bit that the flags and the type use.
const IS_ON: u8 = 0x80;

/// The response of the service processor: a reason and a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Response(u16);

impl Response {
    /// The block contains the information.
    pub const INFORMATION: Self = Self(0x0010);
    /// The function is complete.
    pub const COMPLETE: Self = Self(0x0020);
    /// The block is not in one page.
    pub const CROSSES_PAGE: Self = Self(0x0100);
    /// The block is too short for the information.
    pub const TOO_SHORT: Self = Self(0x0300);
    /// The service processor does not have this function.
    pub const INVALID_COMMAND: Self = Self(0x01F0);
    /// The resource does not exist.
    pub const INVALID_RESOURCE: Self = Self(0x09F0);
    /// There are no events.
    pub const NO_EVENTS: Self = Self(0x60F0);
    /// The operating system does not accept the events that are pending.
    pub const SUPPRESSED: Self = Self(0x62F0);
    /// The length of a part is not correct.
    pub const LENGTH_ERROR: Self = Self(0x72F0);
    /// The type of a part is not correct.
    pub const SYNTAX_ERROR: Self = Self(0x73F0);
    /// The length of the event masks is not correct.
    pub const MASK_LENGTH_ERROR: Self = Self(0x74F0);
    /// The event does not fit into the block.
    pub const TOO_LARGE: Self = Self(0x75F0);
}

/// A copy of a control block. The functions accept each offset. Bytes after the end of the
/// block are zeros, and a change of them has no effect.
pub(crate) struct Block(Vec<u8>);

impl Block {
    /// Reads a block from main storage.
    ///
    /// - `storage`: main storage.
    /// - `address`: the absolute address.
    pub(crate) fn read(storage: &MainStorage, address: u64) -> Result<Self, Addressing> {
        let length: u16 = storage.load(address)?;
        let mut bytes = vec![0; usize::from(length).max(HEADER)];
        storage.read(address, &mut bytes)?;
        Ok(Self(bytes))
    }

    /// Writes the block to main storage.
    ///
    /// - `storage`, `address`: see [`Block::read`].
    pub(crate) fn write(&self, storage: &MainStorage, address: u64) -> Result<(), Addressing> {
        storage.write(address, &self.0)
    }

    /// Returns the length of the block.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns some bytes. The result is `None` if they are not in the block.
    ///
    /// - `offset`: the place of the first byte.
    /// - `length`: the number of bytes.
    pub(crate) fn bytes(&self, offset: usize, length: usize) -> Option<&[u8]> {
        self.0.get(offset..)?.get(..length)
    }

    /// Returns one byte.
    ///
    /// - `offset`: the place.
    pub(crate) fn byte(&self, offset: usize) -> u8 {
        self.0.get(offset).copied().unwrap_or(0)
    }

    /// Returns two bytes as a number.
    ///
    /// - `offset`: the place.
    pub(crate) fn halfword(&self, offset: usize) -> u16 {
        u16::from_be_bytes([self.byte(offset), self.byte(offset + 1)])
    }

    /// Changes some bytes.
    ///
    /// - `offset`: the place of the first byte.
    /// - `bytes`: the new contents.
    pub(crate) fn put(&mut self, offset: usize, bytes: &[u8]) {
        let area = self.0.get_mut(offset..).unwrap_or_default();
        area.iter_mut().zip(bytes).for_each(|(old, &new)| *old = new);
    }

    /// Returns true if the function must complete without an interruption.
    pub(crate) fn is_immediate(&self) -> bool {
        self.byte(FLAGS) & IS_ON != 0
    }

    /// Returns true if the block is in more than one page.
    ///
    /// - `address`: the absolute address of the block.
    pub(crate) fn crosses_page(&self, address: u64) -> bool {
        address / PAGE != (address + self.len() as u64 - 1) / PAGE
    }

    /// Writes the response.
    ///
    /// - `response`: the response.
    pub(crate) fn respond(&mut self, response: Response) {
        self.put(RESPONSE, &response.0.to_be_bytes());
    }

    /// Replaces the contents with one event.
    ///
    /// - `kind`: the type of the event.
    /// - `data`: the data after the header of the event.
    pub(crate) fn put_event(&mut self, kind: EventKind, data: &[u8]) -> Response {
        let length = EVENT_HEADER + data.len();
        let end = HEADER + length;
        if end > self.len() {
            return Response::TOO_LARGE;
        }
        let [high, low] = (length as u16).to_be_bytes();
        self.put(HEADER, &[high, low, kind.0, 0, 0, 0]);
        self.put(HEADER + EVENT_HEADER, data);
        if self.byte(TYPE) & IS_ON != 0 {
            let kind = self.byte(TYPE) & !IS_ON;
            self.put(TYPE, &[kind]);
            self.put(0, &(end as u16).to_be_bytes());
        }
        Response::COMPLETE
    }
}
