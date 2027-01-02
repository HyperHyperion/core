// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// DAT.H        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c and dat.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Dynamic address translation: the change of a virtual address into a real address.
//!
//! The CPU does these steps:
//!
//! 1. Find the [`Designation`] of the address space. It is in a control register, or
//!    the access list contains it (module `access_list`).
//! 2. Look for the page in the lookaside buffer (module `lookaside`).
//! 3. If the buffer does not contain it, read the tables in main storage. Each
//!    architecture has different tables (modules `s370`, `esa390` and `z`). See
//!    [`Arch::walk`].
//!
//! The result is a [`Mapping`], or a [`Fault`] that tells why there is none.

mod access_buffer;
mod access_list;
mod address_space;
mod dispatchable_unit;
mod esa390;
mod lookaside;
mod page_entry;
mod s370;
mod z;

pub(crate) use access_buffer::AccessBuffer;
pub(crate) use access_list::{AccessListBuffer, PRIMARY_LIST};
pub(crate) use esa390::{
    invalid_page_bit as invalid_page_bit_esa390, page_entry as page_entry_esa390,
    walk as walk_esa390,
};
pub(crate) use lookaside::LookasideBuffer;
pub(crate) use s370::{invalid_page_bit as invalid_page_bit_s370, walk as walk_s370};
pub(crate) use z::{LARGE_SEGMENTS, walk as walk_z};

pub(crate) use address_space::{SPACE_NUMBER_REUSE, SUBSPACE_GROUP};

pub use access_list::SecondTableEntry;
pub use address_space::{AddressSpace, Authority, PrimarySpace};
pub use dispatchable_unit::DispatchableUnit;
pub use page_entry::{EntryPlace, PageEntry};
pub use z::{Segment, is_real_space, segment};

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::operand::Operand;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::space::{Location, Space};

/// The name of an address space in the translation-exception identification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceName {
    /// The primary address space.
    Primary = 0,
    /// An address space that the access list contains.
    AccessList = 1,
    /// The secondary address space.
    Secondary = 2,
    /// The home address space.
    Home = 3,
}

impl SpaceName {
    /// Returns the number of the control register that designates the address space.
    /// An address space of the access list has none.
    const fn control(self) -> Option<usize> {
        match self {
            Self::Primary => Some(1),
            Self::AccessList => None,
            Self::Secondary => Some(7),
            Self::Home => Some(13),
        }
    }
}

/// The designation of an address space: the place and the properties of its first
/// translation table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Designation {
    /// The segment-table designation, or the address-space-control element.
    pub bits: u64,
    /// The name of the address space.
    pub name: SpaceName,
    /// The access list does not permit stores.
    pub is_fetch_only: bool,
}

/// One block of virtual storage that the tables translate. The size of a block is
/// the same as for a storage key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// The real address of the block.
    pub frame: u64,
    /// The tables do not permit stores.
    pub is_protected: bool,
    /// The block is in a common segment. All address spaces that are not private
    /// contain the same segment.
    pub is_common: bool,
}

/// The result of address translation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mapping {
    /// The real address.
    pub real: u64,
    /// The address space is private. The rules for low addresses do not apply.
    pub is_private: bool,
    /// The tables do not permit stores.
    pub is_page_protected: bool,
    /// The access list does not permit stores.
    pub is_list_protected: bool,
}

impl Mapping {
    /// Returns the mapping of a real address.
    ///
    /// - `address`: the real address.
    #[inline(always)]
    pub fn of_real(address: u64) -> Self {
        Self { real: address, ..Self::default() }
    }

    /// Returns true if address translation does not permit stores.
    #[inline(always)]
    pub fn is_protected(&self) -> bool {
        self.is_page_protected || self.is_list_protected
    }
}

/// The reason why the CPU cannot translate an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    /// The program interruption code.
    pub code: ProgramCode,
    /// The place in the tables.
    pub place: Place,
}

/// The place in the tables where the CPU found a fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A table is not correct. This always causes an interruption.
    Error,
    /// The segment-table entry at this address is not valid.
    Segment(u64),
    /// The page-table entry at this address is not valid.
    Page(u64),
    /// The table ends before the entry at this address.
    Length(u64),
    /// The region-table entry at this address is not valid.
    Region(u64),
    /// The CPU did not find the first table.
    Space,
}

impl From<ProgramCode> for Fault {
    /// Makes a fault that always causes an interruption.
    ///
    /// - `code`: the program interruption code.
    fn from(code: ProgramCode) -> Self {
        Self { code, place: Place::Error }
    }
}

impl From<Fault> for Trap {
    /// Makes a trap that does not tell the address. Use it if the interruption does not
    /// store one.
    ///
    /// - `fault`: the fault.
    fn from(fault: Fault) -> Self {
        fault.code.into()
    }
}

impl<A: Arch> Cpu<A> {
    /// Finds the designation of an address space.
    ///
    /// - `space`: the address space.
    #[inline(always)]
    pub fn designation(&mut self, space: Space) -> Result<Designation, Fault> {
        let name = match space.register() {
            None => match space {
                Space::SECONDARY => SpaceName::Secondary,
                Space::HOME => SpaceName::Home,
                Space::INSTRUCTION if self.psw.space == Psw::HOME_SPACE_MODE => SpaceName::Home,
                _ => SpaceName::Primary,
            },
            Some((register, is_access_register)) => match self.psw.space {
                Psw::PRIMARY_SPACE_MODE if !is_access_register => SpaceName::Primary,
                Psw::SECONDARY_SPACE_MODE if !is_access_register => SpaceName::Secondary,
                Psw::HOME_SPACE_MODE if !is_access_register => SpaceName::Home,
                // Access register 0 is not available. The operand uses the value 0.
                _ if register.index() == 0 => SpaceName::Primary,
                _ => match self.access_register(register) {
                    0 => SpaceName::Primary,
                    1 => SpaceName::Secondary,
                    token => return self.access_list_designation(register, token),
                },
            },
        };
        let control = name.control().expect("the address space is not in the access list");
        Ok(Designation { bits: self.control[control], name, is_fetch_only: false })
    }

    /// Translates a virtual address. The state of the PSW does not matter.
    ///
    /// - `at`: the virtual address.
    #[inline(always)]
    pub fn map(&mut self, at: Location) -> Result<Mapping, Fault> {
        let designation = self.designation(at.space)?;
        let is_private = designation.bits & A::PRIVATE_SPACE != 0;
        let block = at.address & !(Self::BLOCK_SIZE - 1);
        let page = match self.lookaside.find(block, designation.bits, is_private) {
            Some(page) => page,
            None => self.walk_and_save(designation.bits, block)?,
        };
        Ok(Self::mapping(page, designation, at.address))
    }

    /// Translates the address of a block with the tables, and saves the result.
    ///
    /// - `designation`: the designation of the address space.
    /// - `block`: the virtual address of the block.
    #[cold]
    fn walk_and_save(&mut self, designation: u64, block: u64) -> Result<Page, Fault> {
        let page = A::walk(self, designation, block)?;
        self.lookaside.insert(block, designation, page);
        Ok(page)
    }

    /// Translates a virtual address, but does not use the lookaside buffer. Thus the
    /// result agrees with the tables in main storage.
    ///
    /// - `at`: the virtual address.
    pub fn map_from_tables(&mut self, at: Location) -> Result<Mapping, Fault> {
        let designation = self.designation(at.space)?;
        let page = A::walk(self, designation.bits, at.address & !(Self::BLOCK_SIZE - 1))?;
        Ok(Self::mapping(page, designation, at.address))
    }

    /// Makes a mapping.
    ///
    /// - `page`: the block that contains the address.
    /// - `designation`: the address space.
    /// - `address`: the virtual address.
    #[inline(always)]
    fn mapping(page: Page, designation: Designation, address: u64) -> Mapping {
        Mapping {
            real: page.frame | address & (Self::BLOCK_SIZE - 1),
            is_private: designation.bits & A::PRIVATE_SPACE != 0,
            is_page_protected: page.is_protected,
            is_list_protected: designation.is_fetch_only,
        }
    }

    /// Reads an entry of a translation table.
    ///
    /// - `M`: the type of the entry.
    /// - `absolute`: the absolute address of the entry.
    pub(crate) fn table_entry<M: Operand>(&self, absolute: u64) -> Result<M, Fault> {
        let place = self.locate(absolute, Access::Fetch).map_err(|trap| trap.code)?;
        let entry = M::load(&self.storage, place).map_err(|_| ProgramCode::ADDRESSING)?;
        self.storage.keys().record_access(place, A::KEY_BLOCK, false);
        Ok(entry)
    }

    /// Records the data about a fault for the interruption.
    ///
    /// - `fault`: the fault.
    /// - `at`: the virtual address.
    /// - `access`: the type of access, if the instruction accesses the operand.
    #[cold]
    pub fn translation_exception(
        &mut self,
        fault: Fault,
        at: Location,
        access: Option<Access>,
    ) -> Trap {
        self.access_identification = self.access_identification_of(at.space);
        if fault.code.has_translation_address() {
            let indication = match access {
                _ if !self.instructions().has_facility(ACCESS_INDICATION) => 0,
                None => 0,
                Some(Access::Fetch) => 0x800,
                Some(Access::Store) => 0x400,
            };
            let mut space = self.space_identification(at.space);
            if A::PSW_SIZE != 16
                && space == SpaceName::Secondary as u64
                && self.psw.space & 0x40 == 0
            {
                space |= SECONDARY_ADDRESS;
            }
            let block = at.address & !(Self::BLOCK_SIZE - 1);
            self.translation_address = block | indication | space;
        }
        fault.code.into()
    }

    /// Returns true if two operands are in the same address space. It returns false if
    /// access registers with different contents select the address spaces.
    ///
    /// - `first`, `second`: the address spaces.
    pub fn is_same_space(&self, first: Space, second: Space) -> bool {
        // A register that is not an access register has the token of the primary space.
        let token = |space: Space| match space.register() {
            Some((register, _)) if register.index() != 0 => self.access_register(register),
            _ => 0,
        };
        self.psw.space != Psw::ACCESS_REGISTER_MODE || token(first) == token(second)
    }

    /// Returns the access-register number that an interruption stores.
    ///
    /// - `space`: the address space of the operand.
    pub(crate) fn access_identification_of(&self, space: Space) -> u8 {
        match space.register() {
            Some((register, _))
                if A::translates(&self.psw) && self.psw.space == Psw::ACCESS_REGISTER_MODE =>
            {
                register.number()
            }
            _ => 0,
        }
    }

    /// Returns the bits of the translation-exception identification that tell the
    /// address space.
    ///
    /// - `space`: the address space of the operand.
    pub(crate) fn space_identification(&mut self, space: Space) -> u64 {
        let Ok(designation) = self.designation(space) else { return 0 };
        let mut name = designation.name;
        if name == SpaceName::AccessList {
            // The access list can also contain an address space that has a name.
            let spaces = [SpaceName::Primary, SpaceName::Secondary, SpaceName::Home];
            let origin = |bits: u64| bits & A::TABLE_ORIGIN;
            name = spaces
                .into_iter()
                .find(|name| {
                    let control = name.control().map_or(0, |control| self.control[control]);
                    origin(control) == origin(designation.bits)
                })
                .unwrap_or(name);
        }
        name as u64
    }

    /// Deletes all saved results of address translation in this CPU.
    pub fn purge_lookaside(&mut self) {
        self.lookaside.purge();
        self.forget_accesses();
    }

    /// Deletes the saved results of the storage checks in this CPU. Do this after each change
    /// of the prefix, and of a control register for address translation or protection.
    pub(crate) fn forget_accesses(&mut self) {
        self.accesses.purge();
    }

    /// Deletes all saved access-list entries in this CPU.
    pub fn purge_access_list(&mut self) {
        self.access_list.purge();
    }

    /// Deletes the saved results of address translation in all CPUs. When the function
    /// returns, no CPU uses a result from before the call.
    pub fn purge_all_cpus(&mut self) {
        self.member.purge_others();
        self.purge_lookaside();
        self.purge_access_list();
    }

    /// Deletes the saved results of address translation for an instruction that can select
    /// the CPUs.
    ///
    /// - `mask`: the mask in the instruction. The low bit selects this CPU only, if the
    ///   CPU has the facility for it.
    pub(crate) fn purge_cpus(&mut self, mask: Register) {
        if mask.number() & 1 != 0 && self.instructions().has_facility(LOCAL) {
            self.purge_lookaside();
        } else {
            self.purge_all_cpus();
        }
    }

    /// Deletes the saved results because a CPU requested it.
    pub(crate) fn purge_after_request(&mut self) {
        self.purge_lookaside();
        self.purge_access_list();
        if let Some(host) = &self.host {
            host.purge();
            self.attention = true;
        }
    }
}

/// The facility to delete the saved results in one CPU only.
pub(crate) const LOCAL: u16 = 51;
/// The facility that tells in the translation-exception identification if the access
/// was a fetch or a store.
const ACCESS_INDICATION: u16 = 75;
/// The translation-exception identification is for a secondary address (S/370 and
/// ESA/390 only).
const SECONDARY_ADDRESS: u64 = 0x8000_0000;
