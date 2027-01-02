// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The dispatchable-unit control table: the state of one program that the CPU uses for
//! address spaces. Control register 2 contains its address.

use super::{Fault, Mapping};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::Trap;
use crate::space::Space;

/// The program uses a subspace.
const SUBSPACE_ACTIVE: u32 = 0x8000_0000;
/// The bits of a word that contain the address of an entry of the ASN second table.
const ENTRY: u32 = 0x7FFF_FFC0;

/// A copy of the dispatchable-unit control table.
#[derive(Clone, Copy, Debug)]
pub struct DispatchableUnit {
    /// The absolute address of the table.
    address: u64,
    /// The contents.
    pub words: [u32; 16],
}

impl DispatchableUnit {
    /// Returns the address of the entry of the base space.
    pub fn base_space(&self) -> u64 {
        (self.words[0] & ENTRY).into()
    }

    /// Returns true if the program uses a subspace.
    pub fn is_subspace_active(&self) -> bool {
        self.words[1] & SUBSPACE_ACTIVE != 0
    }

    /// Returns the address of the entry of the subspace that the program used last.
    pub fn subspace(&self) -> u64 {
        (self.words[1] & ENTRY).into()
    }

    /// Returns the sequence number of the subspace that the program used last.
    pub fn subspace_sequence(&self) -> u32 {
        self.words[3]
    }

    /// Tells if the program uses a subspace.
    ///
    /// - `is_active`: true if it uses a subspace.
    pub fn set_subspace_active(&mut self, is_active: bool) {
        self.words[1] &= !SUBSPACE_ACTIVE;
        if is_active {
            self.words[1] |= SUBSPACE_ACTIVE;
        }
    }

    /// Changes the subspace that the program uses.
    ///
    /// - `address`: the address of the entry of the subspace.
    /// - `sequence`: its sequence number.
    pub fn set_subspace(&mut self, address: u64, sequence: u32) {
        self.words[1] = SUBSPACE_ACTIVE | address as u32;
        self.words[3] = sequence;
    }
}

impl<A: Arch> Cpu<A> {
    /// Reads the dispatchable-unit control table.
    pub fn dispatchable_unit(&self) -> Result<DispatchableUnit, Fault> {
        let address = self.absolute(self.control[2] & u64::from(ENTRY));
        Ok(DispatchableUnit { address, words: self.table_words(address)? })
    }

    /// Reads the dispatchable-unit control table for an instruction that changes it.
    pub fn dispatchable_unit_for_update(&mut self) -> Result<DispatchableUnit, Trap> {
        let real = self.control[2] & u64::from(ENTRY);
        let mapping = Mapping::of_real(real);
        if self.is_low_address_protected(real, &mapping) {
            return Err(self.protection_exception(Space::REAL.at(real), &mapping, Access::Store));
        }
        Ok(self.dispatchable_unit()?)
    }

    /// Writes words of the dispatchable-unit control table.
    ///
    /// - `unit`: the new contents.
    /// - `numbers`: the numbers of the words to write.
    pub fn store_dispatchable_unit(
        &mut self,
        unit: &DispatchableUnit,
        numbers: impl IntoIterator<Item = usize>,
    ) -> Result<(), Trap> {
        for number in numbers {
            let place = self.locate(unit.address + 4 * number as u64, Access::Store)?;
            self.storage.store(place, unit.words[number])?;
            self.storage.keys().record_access(place, A::KEY_BLOCK, true);
        }
        Ok(())
    }
}
