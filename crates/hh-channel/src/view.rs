// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Main storage as a channel program sees it: with the storage key and the address limit of
//! the channel program.

use std::ops::Range;

use hh_storage::{KeyBlock, MainStorage, StorageInt};

use crate::status::ChannelStatus;

/// The access of one channel program to main storage.
#[derive(Clone)]
pub(crate) struct View<'a> {
    pub(crate) storage: &'a MainStorage,
    /// The size of the block that one storage key controls.
    pub(crate) key_block: KeyBlock,
    /// The access key, in the high four bits.
    pub(crate) key: u8,
    /// The addresses that the channel program can use. All of them are in main storage.
    pub(crate) addresses: Range<u64>,
}

impl View<'_> {
    /// Examines if the channel program can use an address.
    ///
    /// - `address`: the address.
    pub(crate) fn check(&self, address: u64) -> Result<(), ChannelStatus> {
        if self.addresses.contains(&address) { Ok(()) } else { Err(ChannelStatus::PROGRAM_CHECK) }
    }

    /// Examines the address and the storage key for an access, and records the access in the
    /// storage key. It returns the number of bytes up to the end of the block that the key
    /// controls, or of the permitted addresses.
    ///
    /// - `address`: the address of the first byte.
    /// - `is_store`: true for a store, false for a fetch.
    fn permit(&self, address: u64, is_store: bool) -> Result<u64, ChannelStatus> {
        self.check(address)?;
        let key = self.storage.keys().get(address, self.key_block);
        let is_protected = is_store || key.is_fetch_protected();
        if is_protected && self.key != 0 && self.key != key.access_control() {
            return Err(ChannelStatus::PROTECTION_CHECK);
        }
        self.storage.keys().record_access(address, self.key_block, is_store);
        let size = match self.key_block {
            KeyBlock::TwoK => 0x800,
            KeyBlock::FourK => 0x1000,
        };
        Ok((size - address % size).min(self.addresses.end - address))
    }

    /// Fetches an aligned control word.
    ///
    /// - `address`: the address of the first byte. If it is not a multiple of the size, there
    ///   is a program check.
    pub(crate) fn fetch<T: StorageInt>(&self, address: u64) -> Result<T, ChannelStatus> {
        if !address.is_multiple_of(size_of::<T>() as u64) {
            return Err(ChannelStatus::PROGRAM_CHECK);
        }
        self.permit(address, false)?;
        self.storage.load(address).map_err(|_| ChannelStatus::PROGRAM_CHECK)
    }

    /// Moves bytes between storage and a device, block by block, up to the first block that
    /// the channel program cannot use. An error also contains the number of bytes that it moved.
    ///
    /// - `address`: the address of the first byte.
    /// - `data`: the buffer of the device.
    pub(crate) fn copy(
        &self,
        address: u64,
        mut data: Buffer<'_>,
    ) -> Result<(), (usize, ChannelStatus)> {
        let length = data.len();
        let mut done = 0;
        while done < length {
            let at = address + done as u64;
            let is_store = matches!(data, Buffer::Store(_));
            let size = self.permit(at, is_store).map_err(|status| (done, status))?;
            let end = length.min(done + size as usize);
            let result = match &mut data {
                Buffer::Store(bytes) => self.storage.write(at, &bytes[done..end]),
                Buffer::Fetch(bytes) => self.storage.read(at, &mut bytes[done..end]),
            };
            result.map_err(|_| (done, ChannelStatus::PROGRAM_CHECK))?;
            done = end;
        }
        Ok(())
    }
}

/// The buffer of a device, and the direction of the data.
pub(crate) enum Buffer<'a> {
    /// The channel stores these bytes.
    Store(&'a [u8]),
    /// The channel fetches these bytes.
    Fetch(&'a mut [u8]),
}

impl Buffer<'_> {
    /// Returns the number of bytes.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Store(bytes) => bytes.len(),
            Self::Fetch(bytes) => bytes.len(),
        }
    }

    /// Returns a part of the buffer.
    ///
    /// - `range`: the part.
    pub(crate) fn part(&mut self, range: Range<usize>) -> Buffer<'_> {
        match self {
            Self::Store(bytes) => Buffer::Store(&bytes[range]),
            Self::Fetch(bytes) => Buffer::Fetch(&mut bytes[range]),
        }
    }
}
