// SPDX-License-Identifier: QPL-1.0
// XSTORE.C     (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from xstore.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Expanded storage: the instructions that copy its blocks, and the pages of an address space
//! that are in it.

use hh_storage::{ExpandedBlock, PAGE_SIZE, StorageKey};

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rre;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::space::{Location, Space};
use crate::translation::{Mapping, PageEntry};

/// The instructions for expanded storage.
#[derive(Clone, Copy, Debug)]
pub struct Expanded;

impl<A: Arch> Feature<A> for Expanded {
    fn name(&self) -> &'static str {
        "expanded-storage"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB22E), "PGIN", |cpu, op| copy_block(cpu, op, Access::Store));
        set.add(Two(0xB22F), "PGOUT", |cpu, op| copy_block(cpu, op, Access::Fetch));
        set.add(Two(0xB259), "IESBE", invalidate_block_entry);
    }
}

/// Copies a block between expanded storage and main storage. The storage key does not apply.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains a real address in a page, and `r2` contains the number
///   of the block in expanded storage.
/// - `access`: the type of access to main storage. It is a store for `PGIN`, and a fetch for
///   `PGOUT`.
fn copy_block<A: Arch>(cpu: &mut Cpu<A>, op: Rre, access: Access) -> Result<(), Trap> {
    const COPIED: u8 = 0;
    const NOT_AVAILABLE: u8 = 3;
    cpu.require_supervisor()?;
    let block = cpu.register::<u32>(op.r2).into();
    let storage = cpu.system().expanded_storage();
    let Some(storage) = storage.filter(|storage| block < storage.blocks()) else {
        cpu.psw.condition = NOT_AVAILABLE;
        return Ok(());
    };
    let page = Space::REAL.at(cpu.register_operand(op.r1).address & !(PAGE_SIZE - 1));
    let page = cpu.with_psw(|psw| psw.key = 0, |cpu| cpu.span(page, PAGE_SIZE, access))?.at(0);
    let mut bytes: ExpandedBlock = [0; _];
    if access == Access::Store {
        storage.read(block, &mut bytes)?;
        cpu.storage().write(page, &bytes)?;
    } else {
        cpu.storage().read(page, &mut bytes)?;
        storage.write(block, &bytes)?;
    }
    cpu.psw.condition = COPIED;
    Ok(())
}

/// `IESBE`: tells in a page-table entry that the page is not in expanded storage.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the address of the page table, and `r2` contains a
///   virtual address in the page.
fn invalidate_block_entry<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (table, address): (u64, u64) = (cpu.register(op.r1), cpu.register(op.r2));
    // The byte that contains the bit for `IPTE` also contains this bit.
    let (byte, _) = A::invalid_page_bit(cpu.control[0], table, address)?;
    const IS_IN_EXPANDED_STORAGE: u8 = (entry::IS_IN_EXPANDED_STORAGE >> 8) as u8;
    cpu.update(Space::REAL.at(byte), |entry| entry & !IS_IN_EXPANDED_STORAGE)?;
    cpu.purge_all_cpus();
    Ok(())
}

/// The bits of a page-table entry for a page that is not in main storage.
mod entry {
    /// The storage key does not apply.
    pub const HAS_NO_KEY: u64 = 0x800;
    /// Programs cannot store in the page.
    pub const PROTECTED: u64 = 0x200;
    /// The page is in expanded storage.
    pub const IS_IN_EXPANDED_STORAGE: u64 = 0x100;
    /// A program used the page.
    pub const REFERENCE: u8 = 4;
    /// A program changed the page.
    pub const CHANGE: u8 = 2;
    /// The control program locked the page.
    pub const LOCKED: u64 = 1;
}

/// A page that is in expanded storage.
#[derive(Clone, Copy, Debug)]
pub(super) struct ExpandedPage {
    /// The logical address of the page.
    at: Location,
    /// The absolute address of the page-table entry.
    place: u64,
    /// The page-table entry.
    entry: u64,
    /// The storage key. It is in a second table, which follows the page table.
    key: StorageKey,
    /// The tables or the access list do not permit stores.
    mapping: Mapping,
}

impl ExpandedPage {
    /// Finds a page in expanded storage. It returns `None` if the page is not there.
    ///
    /// - `cpu`: the CPU.
    /// - `at`: the address of a page that is not in main storage.
    pub(super) fn find<A: PageEntry>(cpu: &mut Cpu<A>, at: Location) -> Result<Option<Self>, Trap> {
        if cpu.system().expanded_storage().is_none() {
            return Ok(None);
        }
        let designation = cpu.designation(at.space)?;
        let place = A::page_entry(cpu, designation.bits, at.address)?;
        let entry = A::read_entry(cpu, place.address)?;
        if entry & entry::IS_IN_EXPANDED_STORAGE == 0 {
            return Ok(None);
        }
        let key = cpu.table_entry(place.address + A::distance_to_key(at.address))?;
        let mapping = Mapping {
            is_page_protected: place.is_protected || entry & entry::PROTECTED != 0,
            is_list_protected: designation.is_fetch_only,
            ..Mapping::default()
        };
        let (place, key) = (place.address, StorageKey::new(key));
        Ok(Some(Self { at, place, entry, key, mapping }))
    }

    /// Returns the number of the block.
    fn block(&self) -> u64 {
        self.entry >> 12
    }

    /// Returns true if a program can use the page now.
    ///
    /// - `cpu`: the CPU.
    pub(super) fn is_available<A: Arch>(&self, cpu: &Cpu<A>) -> bool {
        let blocks = cpu.system().expanded_storage().map_or(0, |storage| storage.blocks());
        self.entry & entry::LOCKED == 0 && self.block() < blocks
    }

    /// Causes an exception if the tables or the access list do not permit stores.
    ///
    /// - `cpu`: the CPU.
    pub(super) fn require_store<A: Arch>(&self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        if self.mapping.is_protected() {
            return Err(cpu.protection_exception(self.at, &self.mapping, Access::Store));
        }
        Ok(())
    }

    /// Causes an exception if an access key does not permit an access.
    ///
    /// - `cpu`: the CPU.
    /// - `key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    pub(super) fn require_key<A: Arch>(
        &self,
        cpu: &Cpu<A>,
        key: u8,
        access: Access,
    ) -> Result<(), Trap> {
        let is_permitted =
            self.entry & entry::HAS_NO_KEY != 0 || cpu.is_key_permitted(self.key, key, access);
        if is_permitted { Ok(()) } else { Err(ProgramCode::PROTECTION.into()) }
    }

    /// Records an access in the page-table entry.
    ///
    /// - `cpu`: the CPU.
    /// - `bits`: the bits to turn on.
    fn record<A: PageEntry>(&self, cpu: &Cpu<A>, bits: u8) -> Result<(), Trap> {
        cpu.storage().update(self.place + A::ENTRY_SIZE - 1, |byte| byte | bits)?;
        cpu.storage().keys().record_access(self.place, A::KEY_BLOCK, true);
        Ok(())
    }

    /// Copies the page out of expanded storage.
    ///
    /// - `cpu`: the CPU.
    /// - `into`: the buffer to fill.
    pub(super) fn read<A: PageEntry>(
        &self,
        cpu: &Cpu<A>,
        into: &mut ExpandedBlock,
    ) -> Result<(), Trap> {
        let storage = cpu.system().expanded_storage().ok_or(ProgramCode::ADDRESSING)?;
        storage.read(self.block(), into)?;
        self.record(cpu, entry::REFERENCE)
    }

    /// Copies the page into expanded storage.
    ///
    /// - `cpu`: the CPU.
    /// - `from`: the bytes to copy.
    pub(super) fn write<A: PageEntry>(
        &self,
        cpu: &Cpu<A>,
        from: &ExpandedBlock,
    ) -> Result<(), Trap> {
        let storage = cpu.system().expanded_storage().ok_or(ProgramCode::ADDRESSING)?;
        storage.write(self.block(), from)?;
        self.record(cpu, entry::REFERENCE | entry::CHANGE)
    }
}
