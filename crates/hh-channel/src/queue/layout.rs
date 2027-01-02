// SPDX-License-Identifier: QPL-1.0
// QDIO.H       (C) Copyright Jan Jaeger,   2010-2012
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// Translated to Rust from qdio.h and qeth.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control blocks of the data queues in main storage.
//!
//! - The queue descriptor record contains one descriptor for each queue.
//! - A descriptor has the address of the storage list and of the state block of the queue.
//! - The storage list has the addresses of the 128 buffers of the queue.
//! - The state block has one byte for each buffer. It tells who owns the buffer.
//! - A buffer is a list of 16 elements. Each element is an area of main storage.

use std::fmt;
use std::ops::Range;

use hh_storage::{KeyBlock, MainStorage, PAGE_SIZE, StorageKey};

/// The number of buffers in a queue.
pub(super) const BUFFERS: usize = 128;
/// The number of elements in a buffer.
pub(super) const ELEMENTS: usize = 16;
/// The largest number of queues for one direction.
const MOST_QUEUES: u8 = 32;
/// The number of bytes in an element.
const ELEMENT_SIZE: usize = 16;

/// The states of a buffer.
pub(super) mod state {
    /// The device owns the buffer.
    pub(in crate::queue) const OWNED_BY_DEVICE: u8 = 0x40;
    /// The device can put data into the buffer.
    pub(in crate::queue) const EMPTY: u8 = 0x41;
    /// The device put data into the buffer.
    pub(in crate::queue) const FILLED: u8 = 0x82;
    /// The program put data into the buffer.
    pub(in crate::queue) const PRIMED: u8 = 0x62;
    /// The device got the data from the buffer.
    pub(in crate::queue) const SENT: u8 = 0xA1;
    /// The device could not use the buffer.
    pub(in crate::queue) const ERROR: u8 = 0xFF;
}

/// The reason why a device cannot use a control block or a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// An address is not in main storage.
    Address,
    /// The storage key does not permit an access.
    Protection,
    /// The data and the elements of the buffer do not have the correct length.
    Length,
}

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Address => "an address of the queues is not in main storage",
            Self::Protection => "the storage key does not permit access to the queues",
            Self::Length => "the length of the data in a buffer is not correct",
        })
    }
}

impl std::error::Error for QueueError {}

/// An address in main storage, and the access key for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) address: u64,
    /// The access key, in the high four bits.
    key: u8,
}

impl Place {
    /// Makes a place.
    ///
    /// - `address`: the address.
    /// - `key`: a byte with the access key in the high four bits.
    pub(super) fn new(address: u64, key: u8) -> Self {
        Self { address, key: key & 0xF0 }
    }

    /// Returns a place after this one, with the same key.
    ///
    /// - `distance`: the number of bytes.
    pub(super) fn after(self, distance: usize) -> Self {
        Self { address: self.address.wrapping_add(distance as u64), ..self }
    }
}

/// Main storage as a device with data queues uses it.
#[derive(Clone)]
pub(crate) struct QueueStorage<'a> {
    pub(crate) storage: &'a MainStorage,
    /// The addresses that the device can use.
    pub(crate) addresses: Range<u64>,
}

impl QueueStorage<'_> {
    /// Examines if the device can use an area, and records the access in the storage keys.
    ///
    /// - `place`: the start of the area.
    /// - `length`: the number of bytes.
    /// - `is_store`: true for a store, false for a fetch.
    pub(super) fn permit(
        &self,
        place: Place,
        length: usize,
        is_store: bool,
    ) -> Result<(), QueueError> {
        let end = place.address.checked_add(length as u64).ok_or(QueueError::Address)?;
        if place.address < self.addresses.start || end > self.addresses.end {
            return Err(QueueError::Address);
        }
        let first = place.address & !(PAGE_SIZE - 1);
        for page in (first..end).step_by(PAGE_SIZE as usize) {
            self.permit_page(page, place.key, is_store)?;
        }
        Ok(())
    }

    /// Examines the storage key of a page, and records the access in it.
    ///
    /// - `page`: the address of the page.
    /// - `access`: the access key.
    /// - `is_store`: true for a store, false for a fetch.
    fn permit_page(&self, page: u64, access: u8, is_store: bool) -> Result<(), QueueError> {
        /// The network programs of z/VM and z/OS expect that these keys permit each access.
        const FULL_ACCESS: [u8; 3] = [0x00, 0x60, 0xE0];
        let keys = self.storage.keys();
        let key = keys.get(page, KeyBlock::FourK);
        let is_permitted = FULL_ACCESS.contains(&access)
            || access == key.access_control()
            || !is_store && !key.is_fetch_protected()
            // Hyperion also permits the access if the program changed the page before.
            || key.bits() & StorageKey::CHANGE != 0;
        if !is_permitted {
            return Err(QueueError::Protection);
        }
        keys.record_access(page, KeyBlock::FourK, is_store);
        Ok(())
    }

    /// Gets bytes from storage.
    ///
    /// - `place`: the address and the key of the first byte.
    /// - `into`: the buffer to fill.
    pub(super) fn read(&self, place: Place, into: &mut [u8]) -> Result<(), QueueError> {
        self.permit(place, into.len(), false)?;
        self.storage.read(place.address, into).map_err(|_| QueueError::Address)
    }

    /// Puts bytes into storage.
    ///
    /// - `place`: the address and the key of the first byte.
    /// - `from`: the bytes.
    pub(super) fn write(&self, place: Place, from: &[u8]) -> Result<(), QueueError> {
        self.permit(place, from.len(), true)?;
        self.storage.write(place.address, from).map_err(|_| QueueError::Address)
    }

    /// Sets bits of a byte to one, as one interlocked operation.
    ///
    /// - `place`: the address and the key of the byte.
    /// - `bits`: the bits.
    pub(super) fn set_bits(&self, place: Place, bits: u8) -> Result<(), QueueError> {
        self.permit(place, 1, true)?;
        let result = self.storage.update(place.address, |byte| byte | bits);
        result.map(drop).map_err(|_| QueueError::Address)
    }
}

/// Returns a doubleword of a control block.
///
/// - `block`: the control block.
/// - `at`: the position of the first byte.
fn doubleword(block: &[u8], at: usize) -> u64 {
    block[at..].first_chunk().map_or(0, |bytes| u64::from_be_bytes(*bytes))
}

/// One queue.
#[derive(Clone, Copy, Debug)]
pub(super) struct Queue {
    /// The storage list.
    list: Place,
    /// The state block.
    states: Place,
    /// The access key for the elements of the buffers.
    data_key: u8,
}

impl Queue {
    /// The number of bytes that this module uses in a descriptor.
    const DESCRIPTOR: usize = 0x1E;

    /// Reads the descriptor of a queue, and examines its control blocks.
    ///
    /// - `storage`: main storage.
    /// - `bytes`: the descriptor.
    fn read(storage: &QueueStorage<'_>, bytes: &[u8]) -> Result<Self, QueueError> {
        let bytes = bytes.get(..Self::DESCRIPTOR).ok_or(QueueError::Length)?;
        let (list_key, state_key) = (bytes[0x1C] << 4, bytes[0x1D] << 4);
        let queue = Self {
            list: Place::new(doubleword(bytes, 0x08), list_key),
            states: Place::new(doubleword(bytes, 0x10), state_key),
            data_key: bytes[0x1D],
        };
        storage.permit(queue.states, BUFFERS, true)?;
        storage.permit(queue.list, BUFFERS * size_of::<u64>(), false)?;
        Ok(queue)
    }

    /// Returns the states of all buffers.
    ///
    /// - `storage`: main storage.
    pub(super) fn states(&self, storage: &QueueStorage<'_>) -> [u8; BUFFERS] {
        let mut states = [0; BUFFERS];
        // The function `read` examined the address.
        let _ = storage.storage.read(self.states.address, &mut states);
        states
    }

    /// Returns the state of a buffer.
    ///
    /// - `storage`: main storage.
    /// - `index`: the position of the buffer.
    pub(super) fn state(&self, storage: &MainStorage, index: usize) -> u8 {
        storage.load(self.states.after(index).address).unwrap_or(state::ERROR)
    }

    /// Changes the state of a buffer. All data that the caller put into the buffer are visible
    /// before the new state.
    ///
    /// - `storage`: main storage.
    /// - `index`: the position of the buffer.
    /// - `state`: the new state.
    pub(super) fn set_state(&self, storage: &MainStorage, index: usize, state: u8) {
        let address = self.states.after(index).address;
        // The function `read` examined the address.
        let _ = storage.store(address, state);
        storage.keys().record_access(address, KeyBlock::FourK, true);
    }

    /// Reads the elements of a buffer.
    ///
    /// - `storage`: main storage.
    /// - `index`: the position of the buffer.
    pub(super) fn buffer(
        &self,
        storage: &QueueStorage<'_>,
        index: usize,
    ) -> Result<Buffer, QueueError> {
        let mut address = [0; size_of::<u64>()];
        storage.read(self.list.after(index * address.len()), &mut address)?;
        let place = Place { address: u64::from_be_bytes(address), ..self.list };
        let mut bytes = [0; ELEMENTS * ELEMENT_SIZE];
        storage.read(place, &mut bytes)?;
        let mut elements = [Element::default(); ELEMENTS];
        for (element, bytes) in elements.iter_mut().zip(bytes.chunks(ELEMENT_SIZE)) {
            let [.., a, b, c, d] = doubleword(bytes, 0).to_be_bytes();
            *element = Element {
                flags: [bytes[0], bytes[1], bytes[2], bytes[3]],
                length: u32::from_be_bytes([a, b, c, d]),
                place: Place::new(doubleword(bytes, 8), self.data_key),
            };
        }
        Ok(Buffer { place, elements })
    }
}

/// One area of a buffer.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Element {
    /// See the constants of this type.
    pub(super) flags: [u8; 4],
    pub(super) length: u32,
    pub(super) place: Place,
}

impl Element {
    /// The flag in byte 0 that identifies the last element of a buffer.
    pub(super) const LAST: u8 = 0x40;
    /// The value in byte 0 for the first element of a packet.
    pub(super) const FIRST_PART: u8 = 0x04;
    /// The value in byte 0 for an element that is not the first or the last one of a packet.
    pub(super) const MIDDLE_PART: u8 = 0x08;
    /// The value in byte 0 for the last element of a packet.
    pub(super) const LAST_PART: u8 = 0x0C;
    /// The flag in byte 3 with which the program asks for an interruption.
    pub(super) const INTERRUPT: u8 = 0x40;
}

/// The list of the elements of a buffer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Buffer {
    /// The place of the list.
    place: Place,
    pub(super) elements: [Element; ELEMENTS],
}

impl Buffer {
    /// Stores the flags and the lengths of the first elements again.
    ///
    /// - `storage`: main storage.
    /// - `count`: the number of elements.
    pub(super) fn store(&self, storage: &QueueStorage<'_>, count: usize) -> Result<(), QueueError> {
        for (index, element) in self.elements[..count].iter().enumerate() {
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&element.flags);
            bytes[4..].copy_from_slice(&element.length.to_be_bytes());
            // The program permits this change, although its key can be for fetches only.
            let place = Place { key: 0, ..self.place.after(index * ELEMENT_SIZE) };
            storage.write(place, &bytes)?;
        }
        Ok(())
    }
}

/// All queues of a device.
#[derive(Debug)]
pub(super) struct Queues {
    pub(super) inputs: Vec<Queue>,
    pub(super) outputs: Vec<Queue>,
}

impl Queues {
    /// Reads the queue descriptor record, and tells the program about the device.
    ///
    /// - `storage`: main storage.
    /// - `record`: the record.
    pub(super) fn read(storage: &QueueStorage<'_>, record: &[u8]) -> Result<Self, QueueError> {
        /// The position of the first descriptor.
        const DESCRIPTORS: usize = 0x40;
        /// The number of bytes that the device changes in the information block.
        const CHANGED: usize = 4;
        /// The program can use `SET QUEUE BUFFER STATE` and `EXTRACT QUEUE BUFFER STATE`.
        const HAS_ASSIST: u8 = 0x80;
        /// The program can ask for an interruption with an output buffer.
        const HAS_OUTPUT_INTERRUPTION: u8 = 0x40;
        let (header, mut descriptors) =
            record.split_at_checked(DESCRIPTORS).ok_or(QueueError::Length)?;

        let information = Place::new(doubleword(header, 0x30), header[0x3C]);
        storage.permit(information, CHANGED, true)?;
        storage.set_bits(information.after(2), HAS_ASSIST)?;
        storage.set_bits(information.after(3), HAS_OUTPUT_INTERRUPTION)?;

        let mut read = |count: u8, words: u8| {
            let mut queues = Vec::new();
            for _ in 0..count.min(MOST_QUEUES) {
                queues.push(Queue::read(storage, descriptors)?);
                let size = usize::from(words) * 4;
                descriptors = descriptors.get(size..).ok_or(QueueError::Length)?;
            }
            Ok(queues)
        };
        let inputs = read(header[0x05], header[0x09])?;
        let outputs = read(header[0x07], header[0x0B])?;
        Ok(Self { inputs, outputs })
    }

    /// Returns a queue. The output queues are after the input queues.
    ///
    /// - `index`: the position of the queue.
    pub(super) fn get(&self, index: usize) -> Option<&Queue> {
        self.inputs.iter().chain(&self.outputs).nth(index)
    }
}
