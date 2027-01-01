// SPDX-License-Identifier: QPL-1.0

//! Access to a page-table entry, also if the entry is not valid.
//!
//! This module is not a translation.

use super::{Fault, Place, Segment, is_real_space, page_entry_esa390, segment};
use crate::arch::{Arch, Esa390, ZArch};
use crate::cpu::Cpu;
use crate::program::ProgramCode;

/// The place of a page-table entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryPlace {
    /// The absolute address of the entry.
    pub address: u64,
    /// The entries before this one in the tables do not permit stores.
    pub is_protected: bool,
}

/// An architecture in which programs use the bits of a page-table entry that address
/// translation does not use.
pub trait PageEntry: Arch {
    /// The number of bytes in an entry.
    const ENTRY_SIZE: u64;

    /// Finds the page-table entry of a page. The entry itself can be invalid.
    ///
    /// - `cpu`: the CPU.
    /// - `designation`: the designation of the address space.
    /// - `address`: a virtual address in the page.
    fn page_entry(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<EntryPlace, Fault>;

    /// Reads a page-table entry.
    ///
    /// - `cpu`: the CPU.
    /// - `place`: the absolute address of the entry.
    fn read_entry(cpu: &Cpu<Self>, place: u64) -> Result<u64, Fault>;

    /// Returns the distance from a page-table entry to the byte with the storage key of a page
    /// in expanded storage.
    ///
    /// - `address`: a virtual address in the page.
    fn distance_to_key(address: u64) -> u64;
}

impl PageEntry for Esa390 {
    const ENTRY_SIZE: u64 = 4;

    fn page_entry(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<EntryPlace, Fault> {
        let (entry, _) = page_entry_esa390(cpu, designation, address)?;
        Ok(EntryPlace { address: cpu.absolute(entry), is_protected: false })
    }

    fn read_entry(cpu: &Cpu<Self>, place: u64) -> Result<u64, Fault> {
        cpu.table_entry::<u32>(place).map(u64::from)
    }

    fn distance_to_key(address: u64) -> u64 {
        // A second table starts after the 256 entries of the page table. Its entries have 12
        // bytes, thus each one is 8 bytes more from its page-table entry.
        1024 + (address >> 12 & 0xFF) * 8
    }
}

impl PageEntry for ZArch {
    const ENTRY_SIZE: u64 = 8;

    fn page_entry(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<EntryPlace, Fault> {
        // A real space and a large segment have no page table.
        let no_entry = |place| Fault { code: ProgramCode::PAGE_TRANSLATION, place };
        if is_real_space(designation) {
            return Err(no_entry(Place::Space));
        }
        match segment(cpu, designation, address)? {
            Segment::Table { entry, is_protected, .. } => {
                Ok(EntryPlace { address: entry, is_protected })
            }
            Segment::Large { entry, .. } => Err(no_entry(Place::Segment(entry))),
        }
    }

    fn read_entry(cpu: &Cpu<Self>, place: u64) -> Result<u64, Fault> {
        cpu.table_entry(place)
    }

    fn distance_to_key(_address: u64) -> u64 {
        // A second table, with entries of 8 bytes, starts after the 256 entries of the page
        // table.
        2048
    }
}
