// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The translation tables of z/Architecture: as many as three levels of region tables,
//! segments of 1M, and pages of 4K.

use super::{Fault, Page, Place};
use crate::arch::{Arch, Cr0, ZArch};
use crate::cpu::Cpu;
use crate::program::ProgramCode;

/// The facility that adds segments without a page table.
pub(crate) const LARGE_SEGMENTS: u16 = 8;

/// The entry of a region table or a segment table is not valid.
const INVALID: u64 = 0x20;
/// The tables do not permit stores.
const PROTECTED: u64 = 0x200;
/// The type of the table. In a region-table entry, this is the type of the table that
/// contains the entry. The type of a segment table is 0, and each region table has
/// the type of the table below plus 1.
const TYPE: u64 = 0x0C;
/// The address space has no tables. Virtual addresses are real addresses.
const REAL_SPACE: u64 = 0x20;
/// The segment is common.
const COMMON: u64 = 0x10;
/// The segment has no page table.
const LARGE: u64 = 0x400;
/// The address of a large segment.
const LARGE_FRAME: u64 = !0xF_FFFF;

/// A region table or a segment table. It can contain only a part of the 2048 entries.
#[derive(Clone, Copy, Debug)]
struct Table {
    origin: u64,
    /// The first quarter that the table contains.
    first: u64,
    /// The last quarter that the table contains.
    last: u64,
}

impl Table {
    /// Returns the address of an entry, and true if the table contains it.
    ///
    /// - `index`: the number of the entry.
    fn entry(&self, index: u64) -> (u64, bool) {
        let quarter = index >> 9;
        (self.origin.wrapping_add(8 * index), (self.first..=self.last).contains(&quarter))
    }
}

/// The translation of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    /// The segment has a page table.
    Table {
        /// The address of the page-table entry for the virtual address.
        entry: u64,
        /// The tables do not permit stores.
        is_protected: bool,
        /// The segment is common.
        is_common: bool,
    },
    /// The segment has no page table.
    Large {
        /// The address of the segment-table entry.
        entry: u64,
        /// The block of the segment that contains the virtual address.
        page: Page,
    },
}

/// Reads the region tables and the segment table.
///
/// - `cpu`: the CPU.
/// - `designation`: the address-space-control element. It must not designate a real
///   space.
/// - `address`: the virtual address.
pub fn segment(cpu: &Cpu<ZArch>, designation: u64, address: u64) -> Result<Segment, Fault> {
    let has_large_segments = cpu.control[0] & Cr0::ENHANCED_TRANSLATION != 0
        && cpu.instructions().has_facility(LARGE_SEGMENTS);
    let levels = (designation & TYPE) >> 2;
    // Each level has 11 bits of the address. The segment and the page have 31 bits.
    if levels < 3 && address >> (31 + 11 * levels) != 0 {
        return Err(Fault { code: ProgramCode::ASCE_TYPE, place: Place::Space });
    }

    let mut table =
        Table { origin: designation & ZArch::TABLE_ORIGIN, first: 0, last: designation & 3 };
    let mut is_protected = false;
    for level in (1..=levels).rev() {
        let code = ProgramCode(ProgramCode::REGION_FIRST_TRANSLATION.0 + 3 - level as u16);
        let (place, is_in_table) = table.entry(address >> (20 + 11 * level) & 0x7FF);
        if !is_in_table {
            return Err(Fault { code, place: Place::Space });
        }
        let entry: u64 = cpu.table_entry(place)?;
        if entry & INVALID != 0 {
            return Err(Fault { code, place: Place::Region(place | level) });
        }
        if entry & TYPE != level << 2 {
            return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
        }
        is_protected |= has_large_segments && entry & PROTECTED != 0;
        table =
            Table { origin: entry & ZArch::TABLE_ORIGIN, first: entry >> 6 & 3, last: entry & 3 };
    }

    let code = ProgramCode::SEGMENT_TRANSLATION;
    let (place, is_in_table) = table.entry(address >> 20 & 0x7FF);
    if !is_in_table {
        return Err(Fault { code, place: Place::Length(place) });
    }
    let entry: u64 = cpu.table_entry(place)?;
    if entry & INVALID != 0 {
        return Err(Fault { code, place: Place::Segment(place) });
    }
    let is_common = entry & COMMON != 0;
    if entry & TYPE != 0 || is_common && designation & ZArch::PRIVATE_SPACE != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    }
    is_protected |= entry & PROTECTED != 0;
    if has_large_segments && entry & LARGE != 0 {
        let frame = entry & LARGE_FRAME | address & !LARGE_FRAME & !0xFFF;
        // The entry contains an absolute address. Prefixing exchanges two areas. Thus
        // the same function also changes an absolute address into a real address.
        let page = Page { frame: cpu.absolute(frame), is_protected, is_common };
        return Ok(Segment::Large { entry: place, page });
    }
    let entry = (entry & !0x7FF) + 8 * (address >> 12 & 0xFF);
    Ok(Segment::Table { entry, is_protected, is_common })
}

/// Returns true if an address space has no tables.
///
/// - `designation`: the address-space-control element.
pub fn is_real_space(designation: u64) -> bool {
    designation & REAL_SPACE != 0
}

/// Reads the tables. See [`Arch::walk`].
///
/// - `cpu`: the CPU.
/// - `designation`: the address-space-control element.
/// - `block`: the virtual address of a block.
pub(crate) fn walk(cpu: &Cpu<ZArch>, designation: u64, block: u64) -> Result<Page, Fault> {
    if is_real_space(designation) {
        return Ok(Page { frame: block, ..Page::default() });
    }
    let (address, is_protected, is_common) = match segment(cpu, designation, block)? {
        Segment::Table { entry, is_protected, is_common } => (entry, is_protected, is_common),
        Segment::Large { page, .. } => return Ok(page),
    };
    let entry: u64 = cpu.table_entry(address)?;
    if entry & 0x400 != 0 {
        return Err(Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Page(address) });
    }
    if entry & 0x800 != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    }
    let is_protected = is_protected || entry & PROTECTED != 0;
    Ok(Page { frame: entry & !0xFFF, is_protected, is_common })
}
