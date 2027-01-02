// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// Translated to Rust from channel.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Measurement blocks in main storage, in which the channel subsystem counts channel programs.

use std::sync::{PoisonError, RwLock};

use hh_storage::{KeyBlock, MainStorage};

/// The size of a block.
const BLOCK: u64 = 32;

/// The place of the measurement blocks.
#[derive(Default)]
pub(crate) struct Measurement {
    /// The absolute address of the first block, and the access key.
    blocks: RwLock<Option<(u64, u8)>>,
}

impl Measurement {
    /// Changes the place of the blocks.
    ///
    /// - `blocks`: see [`ChannelSubsystem::set_measurement`](crate::ChannelSubsystem::set_measurement).
    pub fn set(&self, blocks: Option<(u64, u8)>) {
        *self.blocks.write().unwrap_or_else(PoisonError::into_inner) = blocks;
    }

    /// Adds one to the number of channel programs. The result is false if the channel
    /// subsystem cannot access the block.
    ///
    /// - `storage`: main storage.
    /// - `index`: the number of the block. Only one subchannel uses it at the same time.
    pub fn count(&self, storage: &MainStorage, index: u16) -> bool {
        let blocks = *self.blocks.read().unwrap_or_else(PoisonError::into_inner);
        let Some((origin, key)) = blocks else { return true };
        let address = origin + u64::from(index) * BLOCK;
        let Ok(count) = storage.load::<u16>(address) else { return false };
        let keys = storage.keys();
        if key != 0 && keys.get(address, KeyBlock::FourK).access_control() != key {
            return false;
        }
        keys.record_access(address, KeyBlock::FourK, true);
        storage.store(address, count.wrapping_add(1)).is_ok()
    }
}
