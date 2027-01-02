// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// SKEY.H       (C) Copyright "Fish" (David B. Trout), 2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and skey.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Changes to storage keys that depend on the old key.

use hh_storage::{KeyBlock, StorageKey};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::program::{ProgramCode, Trap};
use crate::program_event::Cr9;

/// The conditional-SSKE facility.
pub const CONDITIONAL_KEY: u16 = 10;
/// The mask bit to ignore a different reference bit.
const IGNORE_REFERENCE: u8 = 4;
/// The mask bit to ignore a different change bit.
const IGNORE_CHANGE: u8 = 2;
/// The mask bit to set the keys of more than one block.
pub const KEY_MULTIPLE: u8 = 1;

/// Replaces the key of a 4K block. If the mask has one of the bits to ignore a difference,
/// the function first examines if the change is necessary. It then returns the old key, and
/// true if it changed the key.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `absolute`: the absolute address of the block.
/// - `key`: the new key.
/// - `mask`: the mask of the instruction.
pub fn update_key<A: Arch>(
    cpu: &mut Cpu<A>,
    absolute: u64,
    key: u8,
    mask: u8,
) -> Result<Option<(u8, bool)>, Trap> {
    let mut result = None;
    if mask & (IGNORE_REFERENCE | IGNORE_CHANGE) != 0
        && cpu.instructions().has_facility(CONDITIONAL_KEY)
    {
        let old = cpu.storage_key(absolute, KeyBlock::FourK)?.bits();
        let is_same = |bits: u8| (old ^ key) & bits == 0;
        let is_sufficient = is_same(0xF8)
            && (mask & IGNORE_REFERENCE != 0 && mask & IGNORE_CHANGE != 0
                || mask & IGNORE_REFERENCE == 0 && is_same(StorageKey::REFERENCE)
                || mask & IGNORE_CHANGE == 0 && is_same(StorageKey::CHANGE));
        if is_sufficient {
            return Ok(Some((old, false)));
        }
        result = Some((old, true));
    }
    cpu.set_storage_key(absolute, KeyBlock::FourK, StorageKey::new(key))?;
    cpu.events.record_key(absolute);
    Ok(result)
}

impl<A: Arch> Cpu<A> {
    /// Does an operation for one 4K block, or for each block from an address to the end of
    /// its segment of 1M. After each block, the register contains the address of the next.
    ///
    /// - `register`: the register with the address. It is a real address for one block, and
    ///   an absolute address for a segment.
    /// - `is_segment`: true for a segment.
    /// - `operation`: receives the absolute address of each block.
    pub fn for_each_frame(
        &mut self,
        register: Register,
        is_segment: bool,
        mut operation: impl FnMut(&mut Self, u64) -> Result<(), Trap>,
    ) -> Result<(), Trap> {
        let address = self.address_register(register) & !0xFFF;
        if !is_segment {
            return operation(self, self.absolute(address));
        }
        self.leave_if_guest()?;
        let end = (address | 0xF_FFFF) + 1;
        for block in (address..end).step_by(0x1000) {
            if block >= self.storage().size() {
                return Err(ProgramCode::ADDRESSING.into());
            }
            operation(self, block)?;
            let next = block + 0x1000;
            self.set_address_register(register, self.wrap(next));
            if self.events.has_found(Cr9::KEY) && next < end {
                // The program event must occur immediately after the block.
                self.repeat_instruction();
                break;
            }
        }
        Ok(())
    }
}
