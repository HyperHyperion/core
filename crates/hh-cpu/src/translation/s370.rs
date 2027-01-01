// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The translation tables of S/370.
//!
//! Control register 0 selects segments of 64K or 1M, and pages of 2K or 4K.

use super::{Fault, Page, Place};
use crate::arch::S370;
use crate::cpu::Cpu;
use crate::program::ProgramCode;

/// The bits of control register 0 that select the sizes.
const SIZES: u64 = 0x00F8_0000;
/// The page size is 2K.
const PAGES_2K: u64 = 0x0040_0000;
/// The page size is 4K.
const PAGES_4K: u64 = 0x0080_0000;
/// The segment size is 1M. Otherwise it is 64K.
const SEGMENTS_1M: u64 = 0x0010_0000;

/// The sizes of segments and pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sizes {
    has_4k_pages: bool,
    has_1m_segments: bool,
}

impl Sizes {
    /// Reads the sizes from control register 0.
    ///
    /// - `control`: the register.
    fn read(control: u64) -> Result<Self, ProgramCode> {
        let has_1m_segments = control & SEGMENTS_1M != 0;
        let has_4k_pages = match control & SIZES & !SEGMENTS_1M {
            PAGES_2K => false,
            PAGES_4K => true,
            _ => return Err(ProgramCode::TRANSLATION_SPECIFICATION),
        };
        Ok(Self { has_4k_pages, has_1m_segments })
    }

    /// Returns the distance from the start of the page table to the entry for an
    /// address.
    ///
    /// - `address`: the virtual address.
    fn page_offset(self, address: u64) -> u64 {
        let in_segment = address & if self.has_1m_segments { 0xF_FFFF } else { 0xFFFF };
        2 * (in_segment >> if self.has_4k_pages { 12 } else { 11 })
    }

    /// Returns the bit of a page-table entry that makes the entry invalid. It is in the
    /// second byte.
    fn invalid_bit(self) -> u8 {
        if self.has_4k_pages { 0x08 } else { 0x04 }
    }
}

/// Finds a page-table entry. See [`Arch::invalid_page_bit`](crate::arch::Arch).
///
/// - `control`: control register 0.
/// - `table`: the address of the page table.
/// - `address`: a virtual address in the page.
pub(crate) fn invalid_page_bit(
    control: u64,
    table: u64,
    address: u64,
) -> Result<(u64, u8), ProgramCode> {
    let sizes = Sizes::read(control)?;
    let entry = (table & 0x00FF_FFF8) + sizes.page_offset(address);
    Ok(((entry + 1) & 0x00FF_FFFF, sizes.invalid_bit()))
}

/// Reads the tables. See [`Arch::walk`](crate::arch::Arch::walk).
///
/// - `cpu`: the CPU.
/// - `designation`: the segment-table designation.
/// - `block`: the virtual address of a block.
pub(crate) fn walk(cpu: &Cpu<S370>, designation: u64, block: u64) -> Result<Page, Fault> {
    let sizes = Sizes::read(cpu.control[0])?;
    let segment = block >> if sizes.has_1m_segments { 20 } else { 16 };
    let address = (designation & 0x00FF_FFC0) + 4 * segment;
    // The table length is for segments of 64K. It has units of 16 entries.
    if !sizes.has_1m_segments && block >> 20 > designation >> 24 & 0xFF {
        return Err(Fault {
            code: ProgramCode::SEGMENT_TRANSLATION,
            place: Place::Length(address),
        });
    }
    let entry: u32 = cpu.table_entry(cpu.absolute(address))?;
    if entry & 0x0000_0001 != 0 {
        let place = Place::Segment(address);
        return Err(Fault { code: ProgramCode::SEGMENT_TRANSLATION, place });
    }
    if entry & 0x0F00_0000 != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    }

    let address = u64::from(entry & 0x00FF_FFF8) + sizes.page_offset(block);
    // The length has units of one sixteenth of the largest table.
    let part = block >> if sizes.has_1m_segments { 16 } else { 12 } & 15;
    if part > (entry >> 28).into() {
        return Err(Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Length(address) });
    }
    let page: u16 = cpu.table_entry(cpu.absolute(address))?;
    if page & u16::from(sizes.invalid_bit()) != 0 {
        return Err(Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Page(address) });
    }
    let frame = if sizes.has_4k_pages {
        // Two bits that the architecture did not use extend the address to 26 bits.
        u64::from(page & 0xFFF0) << 8 | u64::from(page & 0x0006) << 23 | block & 0x800
    } else if page & 0x0002 != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    } else {
        u64::from(page & 0xFFF8) << 8
    };
    Ok(Page { frame, is_protected: entry & 0x04 != 0, is_common: entry & 0x02 != 0 })
}
