// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c and control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Address-space numbers.
//!
//! The control program gives a number (ASN) to each address space. The CPU uses two tables
//! to find the address space for a number. Control registers 1, 3, 4, 5 and 7 then contain
//! the primary and the secondary address space.

use super::{DispatchableUnit, Fault, Place, SecondTableEntry};
use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;

/// The facility for instance numbers: the ASN-and-LX-reuse facility.
pub(crate) const SPACE_NUMBER_REUSE: u16 = 6;
/// The bit that tells that an address space is a member of a subspace group.
pub(crate) const SUBSPACE_GROUP: u64 = 0x200;
/// The bit that requests an interruption for a change of storage.
const STORAGE_ALTERATION_EVENT: u64 = 0x80;

/// The bit of control register 14 that permits the translation of address-space numbers.
const NUMBER_TRANSLATION: u64 = 0x8_0000;
/// The bit of a linkage-table designation that permits program calls.
const SUBSYSTEM_LINKAGE: u32 = 0x8000_0000;

/// The use of an address space that an authority table permits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// The address space can become the primary address space.
    Primary = 0x80,
    /// The address space can become the secondary address space.
    Secondary = 0x40,
}

/// The primary or the secondary address space, as the control registers contain it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressSpace {
    /// The address-space number.
    pub number: u16,
    /// The instance number. It has no function if the CPU does not use instance numbers.
    pub instance: u32,
    /// The designation of the translation tables.
    pub designation: u64,
}

/// The primary address space, and the data that the CPU keeps for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimarySpace {
    /// The address space.
    pub space: AddressSpace,
    /// The authorization index that programs in the address space have.
    pub index: u16,
    /// The address of the entry of the address space, or the designation of its linkage
    /// table if the entries are short.
    pub linkage: u32,
}

impl AddressSpace {
    /// Reads an address space from two control registers.
    ///
    /// - `identity`: the register with the number in the low halfword, and the instance in
    ///   the high word.
    /// - `designation`: the other register.
    fn from_control(identity: u64, designation: u64) -> Self {
        Self { number: identity as u16, instance: (identity >> 32) as u32, designation }
    }

    /// Returns a control register with the number of this address space.
    ///
    /// - `old`: the old contents of the register.
    /// - `has_instance`: true to write also the instance number.
    fn identity(&self, old: u64, has_instance: bool) -> u64 {
        let high = if has_instance { self.instance } else { (old >> 32) as u32 };
        u64::from(high) << 32 | old & 0xFFFF_0000 | u64::from(self.number)
    }
}

impl<A: Arch> Cpu<A> {
    /// Returns true if the numbers of address spaces have instance numbers.
    pub fn uses_instances(&self) -> bool {
        self.control[0] & Cr0::SPACE_NUMBER_REUSE != 0
            && self.instructions().has_facility(SPACE_NUMBER_REUSE)
    }

    /// Causes an exception if the CPU does not translate addresses.
    pub fn require_translation(&self) -> Result<(), Trap> {
        if A::translates(&self.psw) { Ok(()) } else { Err(ProgramCode::SPECIAL_OPERATION.into()) }
    }

    /// Causes an exception if the CPU does not translate addresses, or if the program does
    /// not have the authority to read the state of the CPU.
    pub fn require_extraction_authority(&self) -> Result<(), Trap> {
        self.require_translation()?;
        if self.control[0] & Cr0::EXTRACTION_AUTHORITY != 0 {
            return Ok(());
        }
        self.require_supervisor()
    }

    /// Causes an exception if the control program does not permit the translation of
    /// address-space numbers.
    pub fn require_number_translation(&self) -> Result<(), Trap> {
        if self.control[14] & NUMBER_TRANSLATION == 0 {
            return Err(ProgramCode::SPECIAL_OPERATION.into());
        }
        Ok(())
    }

    /// Returns the primary address space.
    pub fn primary_space(&self) -> PrimarySpace {
        PrimarySpace {
            space: AddressSpace::from_control(self.control[4], self.control[1]),
            index: (self.control[4] >> 16) as u16,
            linkage: self.control[5] as u32,
        }
    }

    /// Returns the secondary address space.
    pub fn secondary_space(&self) -> AddressSpace {
        AddressSpace::from_control(self.control[3], self.control[7])
    }

    /// Changes the primary address space.
    ///
    /// - `primary`: the address space.
    /// - `has_instance`: true to change also the instance number.
    pub fn set_primary_space(&mut self, primary: &PrimarySpace, has_instance: bool) {
        let index = u64::from(primary.index) << 16;
        let identity = primary.space.identity(self.control[4], has_instance);
        self.control[1] = primary.space.designation;
        self.forget_accesses();
        self.control[4] = identity & !0xFFFF_0000 | index;
        self.control[5] = self.control[5] & !0xFFFF_FFFF | u64::from(primary.linkage);
    }

    /// Changes the secondary address space.
    ///
    /// - `space`: the address space.
    /// - `has_instance`: true to change also the instance number.
    pub fn set_secondary_space(&mut self, space: &AddressSpace, has_instance: bool) {
        self.control[3] = space.identity(self.control[3], has_instance);
        self.control[7] = space.designation;
        self.forget_accesses();
    }

    /// Returns the entry of the primary address space that control register 5 selects.
    pub fn primary_entry(&self) -> Result<SecondTableEntry, Fault> {
        self.second_table_entry(self.control[5] as u32 & 0x7FFF_FFC0, true)
    }

    /// Returns the designation of the linkage table for program calls. It causes an
    /// exception if the control program does not permit them.
    pub fn linkage_designation(&self) -> Result<u32, Trap> {
        let designation = if A::has_address_space_function(self.control[0]) {
            A::linkage_table_of(&self.primary_entry()?.words)
        } else {
            self.control[5] as u32
        };
        if designation & SUBSYSTEM_LINKAGE == 0 {
            return Err(ProgramCode::SPECIAL_OPERATION.into());
        }
        Ok(designation)
    }

    /// Finds the entry of the ASN second table for an address-space number.
    ///
    /// - `number`: the address-space number.
    pub fn translate_space_number(&self, number: u16) -> Result<SecondTableEntry, Fault> {
        let fault = |code| Fault { code, place: Place::Space };
        let first = (self.control[14] & 0x7_FFFF) << 12 | u64::from(number >> 6) << 2;
        let entry: u32 = self.table_entry(self.absolute(first))?;
        if entry & 0x8000_0000 != 0 {
            return Err(fault(ProgramCode::AFX_TRANSLATION));
        }
        let is_long = A::has_address_space_function(self.control[0]);
        let size: u32 = if is_long { 64 } else { 16 };
        if A::PSW_SIZE != 16 && entry & (size - 1) != 0 {
            return Err(ProgramCode::ASN_TRANSLATION_SPECIFICATION.into());
        }
        // The CPU ignores a carry into bit 0.
        let address = (entry & !(size - 1)).wrapping_add(u32::from(number & 0x3F) * size);
        let entry = self.second_table_entry(address & 0x7FFF_FFFF, is_long)?;
        if entry.is_invalid() {
            return Err(fault(ProgramCode::ASX_TRANSLATION));
        }
        if A::has_reserved_bits(&entry.words, self.control[0]) {
            return Err(ProgramCode::ASN_TRANSLATION_SPECIFICATION.into());
        }
        Ok(entry)
    }

    /// Reads an entry of the ASN second table.
    ///
    /// - `address`: the real address of the entry.
    /// - `is_long`: true if the entry has 16 words, and false if it has 4 words.
    pub fn second_table_entry(
        &self,
        address: u32,
        is_long: bool,
    ) -> Result<SecondTableEntry, Fault> {
        let absolute = self.absolute(address.into());
        let words = if is_long {
            self.table_words(absolute)?
        } else {
            let mut words = [0; 16];
            words[..4].copy_from_slice(&self.table_words::<4>(absolute)?);
            words
        };
        Ok(SecondTableEntry { address: address.into(), words })
    }

    /// Returns the address space that an entry of the ASN second table describes. If it is
    /// the base space of a subspace group, and the program used a subspace, the result is
    /// that subspace.
    ///
    /// - `number`: the address-space number.
    /// - `entry`: the entry.
    pub fn space_of_entry(
        &self,
        number: u16,
        entry: &SecondTableEntry,
    ) -> Result<AddressSpace, Fault> {
        let designation = A::designation_of(&entry.words);
        let designation = self.replace_subspace(designation, entry.address)?;
        Ok(AddressSpace { number, instance: entry.instance(), designation })
    }

    /// Returns the primary address space that an entry of the ASN second table describes.
    ///
    /// - `number`: the address-space number.
    /// - `entry`: the entry.
    pub fn primary_of_entry(
        &self,
        number: u16,
        entry: &SecondTableEntry,
    ) -> Result<PrimarySpace, Fault> {
        let space = self.space_of_entry(number, entry)?;
        let linkage = if A::has_address_space_function(self.control[0]) {
            entry.address as u32
        } else {
            A::linkage_table_of(&entry.words)
        };
        Ok(PrimarySpace { space, index: entry.authorization_index(), linkage })
    }

    /// Returns the designation of the subspace that the program used last, or the
    /// designation of the address space if there is none.
    ///
    /// - `designation`: the designation of the address space.
    /// - `address`: the address of its entry in the ASN second table.
    fn replace_subspace(&self, designation: u64, address: u64) -> Result<u64, Fault> {
        if designation & SUBSPACE_GROUP == 0 || !A::has_address_space_function(self.control[0]) {
            return Ok(designation);
        }
        let unit = self.dispatchable_unit()?;
        if !unit.is_subspace_active() || unit.base_space() != address {
            return Ok(designation);
        }
        let subspace = self.last_subspace(&unit)?;
        Ok(Self::merge_subspace(designation, &subspace))
    }

    /// Reads the entry of the subspace that the program used last.
    ///
    /// - `unit`: the state of the program.
    pub(crate) fn last_subspace(&self, unit: &DispatchableUnit) -> Result<SecondTableEntry, Fault> {
        let subspace = self.second_table_entry(unit.subspace() as u32, true)?;
        let fault = |code| Err(Fault { code, place: Place::Space });
        if subspace.is_invalid() {
            return fault(ProgramCode::ASTE_VALIDITY);
        }
        if subspace.words[5] != unit.subspace_sequence() {
            return fault(ProgramCode::ASTE_SEQUENCE);
        }
        Ok(subspace)
    }

    /// Returns the designation of a subspace. The bits that request interruptions come from
    /// the address space before it.
    ///
    /// - `designation`: the designation of the address space before.
    /// - `subspace`: the entry of the subspace.
    pub(crate) fn merge_subspace(designation: u64, subspace: &SecondTableEntry) -> u64 {
        let events = A::SPACE_SWITCH_EVENT | STORAGE_ALTERATION_EVENT;
        designation & events | A::designation_of(&subspace.words) & !events
    }

    /// Records the data about a fault for the interruption.
    ///
    /// - `fault`: the fault.
    /// - `number`: the address-space number, or the program-call number.
    #[cold]
    pub fn space_exception(&mut self, fault: impl Into<Trap>, number: u32) -> Trap {
        self.access_identification = 0;
        self.translation_address = number.into();
        fault.into()
    }

    /// Returns the exception for an instance number that is not correct.
    ///
    /// - `authority`: the use of the address space.
    #[cold]
    pub fn instance_exception(&mut self, authority: Authority) -> Trap {
        self.access_identification = match authority {
            Authority::Primary => 0x20,
            Authority::Secondary => 0x10,
        };
        ProgramCode::ASTE_INSTANCE.into()
    }

    /// Returns the trap for a change of the primary address space, if the control program
    /// requested an interruption for it. The instruction must be complete.
    ///
    /// - `old`: the primary address space before the instruction.
    pub(crate) fn space_switch_event(&mut self, old: &AddressSpace) -> Result<(), Trap> {
        let has_event = |designation: u64| designation & A::SPACE_SWITCH_EVENT != 0;
        if !has_event(old.designation) && !has_event(self.control[1]) {
            return Ok(());
        }
        let event = if has_event(old.designation) { 0x8000_0000 } else { 0 };
        Err(self.space_exception(ProgramCode::SPACE_SWITCH, event | u32::from(old.number)))
    }

    /// Returns the trap for a change to or from the home-space mode, if the control program
    /// requested an interruption for it. The instruction must be complete.
    ///
    /// - `old`: the value of [`Psw::space`] before the instruction.
    pub(crate) fn home_space_event(&mut self, old: u8) -> Result<(), Trap> {
        let is_home = self.psw.space == Psw::HOME_SPACE_MODE;
        let has_event = |control: usize| self.control[control] & A::SPACE_SWITCH_EVENT != 0;
        if is_home == (old == Psw::HOME_SPACE_MODE) || !has_event(1) && !has_event(13) {
            return Ok(());
        }
        // The interruption tells the number of the address space that the program used.
        let (space, control) = if is_home { (self.control[4] & 0xFFFF, 1) } else { (0, 13) };
        self.translation_address = space | if has_event(control) { 0x8000_0000 } else { 0 };
        Err(ProgramCode::SPACE_SWITCH.into())
    }
}
