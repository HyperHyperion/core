// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The translation tables of ESA/390: segments of 1M, and pages of 4K.

use super::{Fault, Page, Place};
use crate::arch::{Arch, Cr0, Esa390};
use crate::cpu::Cpu;
use crate::program::ProgramCode;

/// The only permitted value of [`Cr0::TRANSLATION_FORMAT`].
const FORMAT: u64 = 0x00B0_0000;

/// Causes a fault if control register 0 does not select the ESA/390 tables.
///
/// - `control`: the register.
fn require_format(control: u64) -> Result<(), ProgramCode> {
    if control & Cr0::TRANSLATION_FORMAT != FORMAT {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION);
    }
    Ok(())
}

/// Finds a page-table entry. See [`Arch::invalid_page_bit`].
///
/// - `control`: control register 0.
/// - `table`: the address of the page table.
/// - `address`: a virtual address in the page.
pub(crate) fn invalid_page_bit(
    control: u64,
    table: u64,
    address: u64,
) -> Result<(u64, u8), ProgramCode> {
    require_format(control)?;
    let entry = (table & 0x7FFF_FFC0) + (address >> 12 & 0xFF) * 4;
    Ok(((entry + 2) & 0x7FFF_FFFF, 0x04))
}

/// Reads the segment table. It returns the real address of the page-table entry, and true if
/// the segment is common.
///
/// - `cpu`: the CPU.
/// - `designation`: the segment-table designation.
/// - `block`: the virtual address of a block.
pub(crate) fn page_entry(
    cpu: &Cpu<Esa390>,
    designation: u64,
    block: u64,
) -> Result<(u64, bool), Fault> {
    require_format(cpu.control[0])?;
    let address = (designation & Esa390::TABLE_ORIGIN) + (block >> 20 & 0x7FF) * 4;
    // The table length has units of 16 entries.
    if block >> 24 > designation & 0x7F {
        return Err(Fault {
            code: ProgramCode::SEGMENT_TRANSLATION,
            place: Place::Length(address),
        });
    }
    let entry: u32 = cpu.table_entry(cpu.absolute(address))?;
    if entry & 0x20 != 0 {
        let place = Place::Segment(address);
        return Err(Fault { code: ProgramCode::SEGMENT_TRANSLATION, place });
    }
    let is_common = entry & 0x10 != 0;
    if entry & 0x8000_0000 != 0 || is_common && designation & Esa390::PRIVATE_SPACE != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    }

    let address = u64::from(entry & 0x7FFF_FFC0) + (block >> 12 & 0xFF) * 4;
    if block >> 16 & 15 > (entry & 15).into() {
        return Err(Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Length(address) });
    }
    Ok((address, is_common))
}

/// Reads the tables. See [`Arch::walk`].
///
/// - `cpu`: the CPU.
/// - `designation`: the segment-table designation.
/// - `block`: the virtual address of a block.
pub(crate) fn walk(cpu: &Cpu<Esa390>, designation: u64, block: u64) -> Result<Page, Fault> {
    let (address, is_common) = page_entry(cpu, designation, block)?;
    let page: u32 = cpu.table_entry(cpu.absolute(address))?;
    if page & 0x400 != 0 {
        return Err(Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Page(address) });
    }
    if page & 0x8000_0900 != 0 {
        return Err(ProgramCode::TRANSLATION_SPECIFICATION.into());
    }
    Ok(Page { frame: (page & 0x7FFF_F000).into(), is_protected: page & 0x200 != 0, is_common })
}
