// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// SKEY.H       (C) Copyright "Fish" (David B. Trout), 2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and skey.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The storage keys of a virtual machine.
//!
//! The host program and the virtual machine both use the reference and change bits. Thus the
//! bits that one of them sets to zero must be saved for the other. Also, the host can take
//! the frame of a page away, and the page then has no storage key. The saved bits, and the
//! key of such a page, are in the page status table, which follows the page table of the host.
//! Without this table, the host program supplies one byte for each page.

use hh_storage::{KeyBlock, MainStorage, StorageKey};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::Trap;

use super::descriptor::field;
use super::host::Host;
use super::interception::{Leave, require_frame};

/// The reference and the change bit.
const USE: u8 = StorageKey::REFERENCE | StorageKey::CHANGE;
/// The bits of a key without the reference and the change bit.
const PROTECTION: u8 = 0xF8;
/// The distance from the saved bits of the virtual machine to those of the host.
const HOST_SHIFT: u32 = 4;
/// A CPU changes the key and its saved bits.
const LOCKED: u8 = 0x80;
/// The number of times that the CPU tries to get the lock before it does other work.
const ATTEMPTS: u32 = 1 << 12;

/// The places of the two parts of a storage key of a virtual machine.
#[derive(Clone, Copy, Debug)]
struct KeyPlace {
    /// The place of the page in main storage, if it has a frame.
    frame: Option<u64>,
    /// The place of the byte with the key of a page without a frame.
    key: Option<u64>,
    /// The place of the saved bits.
    saved: u64,
}

/// A key that is locked. Only this CPU can use its saved bits.
struct Locked<'a> {
    storage: &'a MainStorage,
    place: KeyPlace,
    /// The saved bits, without the lock.
    saved: u8,
}

impl Locked<'_> {
    /// Returns the key of the frame, or the key of a page without a frame.
    fn bits(&self) -> u8 {
        match (self.place.frame, self.place.key) {
            (Some(frame), _) => self.storage.keys().get(frame, KeyBlock::FourK).bits(),
            (None, Some(key)) => self.storage.load::<u8>(key).unwrap_or(0) & PROTECTION,
            (None, None) => 0,
        }
    }

    /// Returns the key that the virtual machine sees.
    fn visible(&self) -> StorageKey {
        StorageKey::new(self.bits() | self.saved & USE)
    }

    /// Changes the saved bits. The bits of the key are then also in the saved bits of the
    /// host.
    ///
    /// - `guest`: the new bits of the virtual machine.
    fn save(&mut self, guest: u8) {
        let used = if self.place.frame.is_some() { self.bits() & USE } else { 0 };
        self.saved = self.saved & !USE | used << HOST_SHIFT | guest & USE;
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // The function that made the lock used the same address.
        let _ = self.storage.store(self.place.saved, self.saved);
    }
}

impl Host {
    /// Returns the places of the storage key of a page. The result is `None` if the host
    /// program must do the instruction.
    ///
    /// - `absolute`: an absolute address in the page.
    fn key_place(&self, absolute: u64) -> Option<KeyPlace> {
        let frame = self.find(absolute);
        if self.uses_page_status() {
            let status = self.page_status(absolute)?;
            return Some(KeyPlace { frame, key: Some(status), saved: status + 1 });
        }
        frame?;
        let table: u32 = self.descriptor.load(field::SAVED_BITS);
        let saved = self.locate_in_host(u64::from(table) + (absolute >> 12))?;
        Some(KeyPlace { frame, key: None, saved })
    }

    /// Returns true if the saved bits are in the page status table.
    fn uses_page_status(&self) -> bool {
        /// The storage-key assist is on. A z/Architecture host always uses it.
        const KEY_ASSIST: u8 = 0x80;
        self.descriptor.is_long() || self.descriptor.has(field::SAVED_BITS, KEY_ASSIST)
    }

    /// Returns true if the virtual machine uses the real storage keys, without saved bits.
    fn uses_real_keys(&self) -> bool {
        const REAL_KEYS: u8 = 0x10;
        self.uses_page_status() && self.descriptor.has(field::KEY_MODE, REAL_KEYS)
    }
}

impl<A: Arch> Cpu<A> {
    /// Returns the host if the virtual machine has saved bits for its storage keys.
    fn key_host(&self) -> Option<&Host> {
        self.paging_host().filter(|host| !host.uses_real_keys())
    }

    /// Locks a storage key of the virtual machine.
    ///
    /// - `host`: the host.
    /// - `absolute`: an absolute address in the page.
    fn lock_key(&self, host: &Host, absolute: u64) -> Result<Locked<'_>, Trap> {
        host.require_address(absolute)?;
        let Some(place) = host.key_place(absolute) else {
            return Err(host.leave(Leave::Instruction { is_completed: false }));
        };
        for _ in 0..ATTEMPTS {
            let old = self.storage.update(place.saved, |byte| byte | LOCKED)?;
            if old & LOCKED == 0 {
                return Ok(Locked { storage: &self.storage, place, saved: old });
            }
            std::hint::spin_loop();
        }
        Err(host.leave(Leave::HostWork))
    }

    /// Returns a storage key.
    ///
    /// - `absolute`: an absolute address in the block.
    /// - `block`: the size of the block.
    pub fn storage_key(&self, absolute: u64, block: KeyBlock) -> Result<StorageKey, Trap> {
        if let Some(host) = self.key_host() {
            return Ok(self.lock_key(host, absolute)?.visible());
        }
        let place = require_frame(self, absolute)?;
        Ok(self.storage.keys().get(place, block))
    }

    /// Replaces a storage key.
    ///
    /// - `absolute`: an absolute address in the block.
    /// - `block`: the size of the block.
    /// - `key`: the new key.
    pub fn set_storage_key(
        &mut self,
        absolute: u64,
        block: KeyBlock,
        key: StorageKey,
    ) -> Result<(), Trap> {
        let keys = self.storage.keys();
        let Some(host) = self.key_host() else {
            keys.set(require_frame(self, absolute)?, block, key);
            return Ok(());
        };
        let mut locked = self.lock_key(host, absolute)?;
        locked.save(key.bits());
        let protection = key.bits() & PROTECTION;
        if let Some(place) = locked.place.key {
            self.storage.store(place, protection)?;
        }
        if let Some(frame) = locked.place.frame {
            // The host has keys for blocks of 4K.
            keys.set(frame, KeyBlock::FourK, StorageKey::new(protection));
        }
        Ok(())
    }

    /// Sets the reference bit of a storage key to zero, and returns the old key.
    ///
    /// - `absolute`: an absolute address in the block.
    /// - `block`: the size of the block.
    pub fn reset_reference(&mut self, absolute: u64, block: KeyBlock) -> Result<StorageKey, Trap> {
        let keys = self.storage.keys();
        if let Some(host) = self.key_host() {
            let mut locked = self.lock_key(host, absolute)?;
            let old = locked.visible();
            locked.save(old.bits() & !StorageKey::REFERENCE);
            if let Some(frame) = locked.place.frame {
                keys.reset_bits(frame, KeyBlock::FourK, StorageKey::REFERENCE);
            }
            return Ok(old);
        }
        let place = require_frame(self, absolute)?;
        let old = keys.get(place, block);
        keys.reset_bits(place, block, StorageKey::REFERENCE);
        Ok(old)
    }

    /// Causes an interception if the CPU is in a virtual machine.
    pub(crate) fn leave_if_guest(&self) -> Result<(), Trap> {
        match self.paging_host() {
            Some(host) => Err(host.leave(Leave::Instruction { is_completed: false })),
            None => Ok(()),
        }
    }
}
