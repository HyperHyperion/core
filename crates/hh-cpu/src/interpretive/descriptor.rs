// SPDX-License-Identifier: QPL-1.0
// SIE.H        (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from sie.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The state description: the block in which the host program describes a virtual machine.

use std::sync::Arc;

use hh_storage::{KeyBlock, MainStorage};

use crate::operand::Operand;

/// The distance from a field of the prefix area to the same field in the state description.
/// An interception stores the data of an interruption there.
pub const PREFIX_FIELDS: u64 = 0x40;

/// The places of the fields that both forms of the state description have.
pub mod field {
    /// The requests to the virtual machine. See [`request`](super::request).
    pub const REQUESTS: u64 = 0x00;
    /// The state of the virtual machine. See [`state`](super::state).
    pub const STATE: u64 = 0x01;
    /// The mode of the machine. See [`machine`](super::machine).
    pub const MACHINE: u64 = 0x02;
    /// The mode of the CPU. See [`mode`](super::mode).
    pub const MODE: u64 = 0x03;
    /// The prefix register.
    pub const PREFIX: u64 = 0x04;
    /// The time that the virtual machine did not execute, for its interval timer.
    pub const RESIDUE: u64 = 0x24;
    /// The CPU timer.
    pub const CPU_TIMER: u64 = 0x28;
    /// The clock comparator.
    pub const CLOCK_COMPARATOR: u64 = 0x30;
    /// The time of the virtual machine minus the time of the host.
    pub const EPOCH: u64 = 0x38;
    /// The supervisor calls that cause an interception.
    pub const SUPERVISOR_CALLS: u64 = 0x40;
    /// The control registers for which a load causes an interception.
    pub const LOADED_CONTROLS: u64 = 0x44;
    /// Four bytes that select other interceptions.
    pub const INTERCEPTIONS: u64 = 0x48;
    /// Four bytes that select functions.
    pub const FUNCTIONS: u64 = 0x4C;
    /// The reason of the interception.
    pub const REASON: u64 = 0x50;
    /// Data about the interception. See [`status`](super::status).
    pub const STATUS: u64 = 0x51;
    /// The address of the last host CPU.
    pub const LAST_CPU: u64 = 0x52;
    /// Ten bytes: the instruction that caused the interception, or the error.
    pub const PARAMETERS: u64 = 0x56;
    /// The place of the saved reference and change bits. The first byte also contains a bit
    /// for the storage-key assist.
    pub const SAVED_BITS: u64 = 0x60;
    /// A byte that selects more functions.
    pub const EXTENSIONS: u64 = 0x61;
    /// A byte that tells if the virtual machine uses the real storage keys.
    pub const KEY_MODE: u64 = 0x62;
    /// The place of the system control area.
    pub const CONTROL_AREA: u64 = 0x64;
    /// The number of the zone.
    pub const ZONE: u64 = 0x74;
}

/// The places of the fields that only the long form has.
pub mod long {
    /// The high half of [`field::CONTROL_AREA`](super::field::CONTROL_AREA).
    pub const CONTROL_AREA_HIGH: u64 = 0x5C;
    /// The first address of the virtual machine in the address space of the host.
    pub const ORIGIN: u64 = 0x80;
    /// The last address, in the same address space.
    pub const LAST: u64 = 0x88;
    /// The address of the last instruction that did not continue in sequence.
    pub const BREAKING_EVENT: u64 = 0x180;
    /// The address of the facility list.
    pub const FACILITIES: u64 = 0x1A0;
    /// The address of the block for the data about an aborted transaction.
    pub const TRANSACTION_BLOCK: u64 = 0x1E8;
}

/// The places of the fields that only the short form has.
pub mod short {
    /// The first address of the virtual machine, in units of 64K.
    pub const ORIGIN: u64 = 0x08;
    /// The last block of 64K of the virtual machine.
    pub const LAST: u64 = 0x0A;
}

/// The bits of [`field::REQUESTS`].
pub mod request {
    /// The virtual machine must stop.
    pub const STOP: u8 = 0x04;
    /// An input/output interruption is pending.
    pub const INPUT_OUTPUT: u8 = 0x02;
    /// An external interruption is pending.
    pub const EXTERNAL: u8 = 0x01;
}

/// The bits of [`field::STATE`].
pub mod state {
    /// An interruption of the interval timer is pending. Only the short form has this bit.
    pub const INTERVAL_TIMER: u8 = 0x80;
    /// Timer interruptions occur without an interception.
    pub const OWN_TIMERS: u8 = 0x02;
}

/// The bits of [`field::MACHINE`].
pub mod machine {
    /// The virtual machine has a region of main storage.
    pub const REGION: u8 = 0x80;
    /// z/Architecture.
    pub const Z_ARCHITECTURE: u8 = 0x08;
    /// The program can use the data spaces of the host.
    pub const DATA_SPACES: u8 = 0x01;
}

/// The bits of [`field::MODE`].
pub mod mode {
    /// ESA/390.
    pub const ESA390: u8 = 0x20;
    /// S/370.
    pub const S370: u8 = 0x10;
    /// The absolute addresses are the addresses of main storage.
    pub const PREFERRED: u8 = 0x08;
    /// The interval timer is off.
    pub const NO_INTERVAL_TIMER: u8 = 0x04;
    /// A program event causes an interception.
    pub const PROGRAM_EVENTS: u8 = 0x01;
}

/// The bits of [`field::STATUS`].
pub mod status {
    /// [`field::PARAMETERS`](super::field::PARAMETERS) contains an instruction.
    pub const HAS_INSTRUCTION: u8 = 0x80;
    /// An execute instruction executed the instruction.
    pub const IS_TARGET: u8 = 0x01;
    /// The execute instruction has six bytes.
    pub const LONG_EXECUTE: u8 = 0x60;
}

/// One state description in main storage.
///
/// An ESA/390 host uses a short form of 256 bytes. A z/Architecture host uses a long form of
/// 512 bytes. Other CPUs can change some fields while the virtual machine executes. Thus the
/// functions read and write main storage each time.
#[derive(Clone, Debug)]
pub struct Descriptor {
    storage: Arc<MainStorage>,
    address: u64,
    is_long: bool,
}

impl Descriptor {
    /// Describes a block in main storage. The caller examined that main storage contains it.
    ///
    /// - `storage`: main storage.
    /// - `address`: the absolute address of the block.
    /// - `is_long`: true for the long form.
    pub fn new(storage: &Arc<MainStorage>, address: u64, is_long: bool) -> Self {
        Self { storage: Arc::clone(storage), address, is_long }
    }

    /// Returns the number of bytes in a state description.
    ///
    /// - `is_long`: true for the long form.
    pub const fn size(is_long: bool) -> u64 {
        if is_long { 0x200 } else { 0x100 }
    }

    /// Returns true for the long form.
    pub fn is_long(&self) -> bool {
        self.is_long
    }

    /// Returns the address of a field in main storage.
    ///
    /// - `offset`: the place of the field.
    pub fn at(&self, offset: u64) -> u64 {
        self.address + offset
    }

    /// Reads a field.
    ///
    /// - `offset`: the place of the field.
    pub fn load<M: Operand>(&self, offset: u64) -> M {
        M::load(&self.storage, self.at(offset)).expect("main storage contains the block")
    }

    /// Writes a field.
    ///
    /// - `offset`: the place of the field.
    /// - `value`: the new value.
    pub fn store(&self, offset: u64, value: impl Operand) {
        value.store(&self.storage, self.at(offset)).expect("main storage contains the block");
    }

    /// Writes bytes.
    ///
    /// - `offset`: the place of the first byte.
    /// - `bytes`: the bytes.
    pub fn store_bytes(&self, offset: u64, bytes: &[u8]) {
        self.storage.write(self.at(offset), bytes).expect("main storage contains the block");
    }

    /// Returns true if one or more bits of a byte are on.
    ///
    /// - `offset`: the place of the byte.
    /// - `mask`: the bits.
    pub fn has(&self, offset: u64, mask: u8) -> bool {
        self.load::<u8>(offset) & mask != 0
    }

    /// Records in the storage key that the CPU changed the block.
    pub fn record_change(&self) {
        self.storage.keys().record_access(self.address, KeyBlock::FourK, true);
    }

    /// Returns the place of the system control area, if there is one.
    pub fn control_area(&self) -> Option<u64> {
        let high = if self.is_long() { self.load::<u32>(long::CONTROL_AREA_HIGH) } else { 0 };
        let low = self.load::<u32>(field::CONTROL_AREA) & !0xF;
        let address = u64::from(high) << 32 | u64::from(low);
        (address != 0).then_some(address)
    }

    /// Returns the place of the facility list, if there is one.
    pub fn facility_list(&self) -> Option<u64> {
        if !self.is_long() {
            return None;
        }
        let address = self.load::<u32>(long::FACILITIES) & 0x7FFF_FFF8;
        (address != 0).then_some(address.into())
    }

    /// Returns the place of the PSW.
    fn psw_place(&self) -> u64 {
        if self.is_long { 0x90 } else { 0x18 }
    }

    /// Reads the PSW. A short PSW is in the first half of the result.
    pub fn psw(&self) -> [u8; 16] {
        let mut bytes = [0; 16];
        let length = if self.is_long { 16 } else { 8 };
        self.storage
            .read(self.at(self.psw_place()), &mut bytes[..length])
            .expect("main storage contains the block");
        bytes
    }

    /// Writes the PSW.
    ///
    /// - `psw`: 8 or 16 bytes.
    pub fn store_psw(&self, psw: &[u8]) {
        self.store_bytes(self.psw_place(), psw);
    }

    /// Returns the place of the TOD programmable field.
    pub fn programmable_field(&self) -> u64 {
        if self.is_long { 0x6E } else { 0x54 }
    }

    /// Reads a register. Its size is 32 bits in the short form and 64 bits in the long form.
    ///
    /// - `offset`: the place of the register.
    fn load_register(&self, offset: u64) -> u64 {
        if self.is_long { self.load(offset) } else { self.load::<u32>(offset).into() }
    }

    /// Writes a register.
    ///
    /// - `offset`: the place of the register.
    /// - `value`: the contents.
    fn store_register(&self, offset: u64, value: u64) {
        if self.is_long { self.store(offset, value) } else { self.store(offset, value as u32) }
    }

    /// Returns the place of a register in a group of registers.
    ///
    /// - `short`, `long`: the place of the first register in each form.
    /// - `index`: the number of the register in the group.
    fn register_place(&self, short: u64, long: u64, index: usize) -> u64 {
        if self.is_long { long + 8 * index as u64 } else { short + 4 * index as u64 }
    }

    /// Reads the control registers.
    pub fn controls(&self) -> [u64; 16] {
        std::array::from_fn(|index| self.load_register(self.register_place(0x80, 0x100, index)))
    }

    /// Writes the control registers.
    ///
    /// - `controls`: the contents.
    pub fn store_controls(&self, controls: &[u64; 16]) {
        for (index, &value) in controls.iter().enumerate() {
            self.store_register(self.register_place(0x80, 0x100, index), value);
        }
    }

    /// Reads the general registers 14 and 15. The other registers are in the host CPU.
    pub fn last_registers(&self) -> [u64; 2] {
        std::array::from_fn(|index| self.load_register(self.register_place(0x10, 0xA0, index)))
    }

    /// Writes the general registers 14 and 15.
    ///
    /// - `registers`: the contents.
    pub fn store_last_registers(&self, registers: [u64; 2]) {
        for (index, value) in registers.into_iter().enumerate() {
            self.store_register(self.register_place(0x10, 0xA0, index), value);
        }
    }
}
