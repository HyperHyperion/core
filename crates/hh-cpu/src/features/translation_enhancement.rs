// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The facilities of z/Architecture for address translation:
//!
//! - [`TranslationEnhancement1`] contains `IDTE` and `CSPG`.
//! - [`TranslationEnhancement2`] contains `LPTEA`.
//! - [`EnhancedTranslation1`] adds segments without a page table, and contains `PFMF`.

use super::handlers::{compare_and_swap_and_purge, update_key};
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Rre, RrfA};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::space::Space;
use crate::translation::{self, Fault, LARGE_SEGMENTS, Page, Place, Segment};

/// The DAT-enhancement facility 1.
#[derive(Clone, Copy, Debug)]
pub struct TranslationEnhancement1;

impl Feature<ZArch> for TranslationEnhancement1 {
    fn name(&self) -> &'static str {
        "dat-enhancement-1"
    }

    fn facilities(&self) -> &'static [u16] {
        &[3]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation", "broadcast-purging"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB98E), "IDTE", invalidate_table_entry);
        set.add(Two(0xB98A), "CSPG", compare_and_swap_and_purge::<ZArch, u64>);
    }
}

/// The DAT-enhancement facility 2. It has no facility bit.
#[derive(Clone, Copy, Debug)]
pub struct TranslationEnhancement2;

impl Feature<ZArch> for TranslationEnhancement2 {
    fn name(&self) -> &'static str {
        "dat-enhancement-2"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9AA), "LPTEA", load_page_table_entry_address);
    }
}

/// The enhanced-DAT facility 1. The translation of addresses and `SSKE` examine its
/// facility bit.
#[derive(Clone, Copy, Debug)]
pub struct EnhancedTranslation1;

impl Feature<ZArch> for EnhancedTranslation1 {
    fn name(&self) -> &'static str {
        "enhanced-dat-1"
    }

    fn facilities(&self) -> &'static [u16] {
        &[LARGE_SEGMENTS]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation", "storage-key-extended"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9AF), "PFMF", perform_frame_management);
    }
}

/// `IDTE`: makes entries of a region table or a segment table invalid, and deletes the
/// saved results of address translation.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the address and the type of the table. `r2`
///   contains a virtual address and the number of more entries.
fn invalidate_table_entry(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (table, address): (u64, u64) = (cpu.register(op.r1), cpu.register(op.r2));
    if address & 0x000F_F000 != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let only_purges = address & 0x800 != 0;
    if !only_purges {
        let level = table >> 2 & 3;
        let index = address >> (20 + 11 * level) & 0x7FF;
        let first = (table & ZArch::TABLE_ORIGIN).wrapping_add(8 * index);
        for number in 0..=address & 0x7FF {
            // The last byte of an entry contains the bit that makes it invalid.
            let byte = first.wrapping_add(8 * number + 7);
            cpu.update(Space::REAL.at(byte), |entry| entry | 0x20)?;
        }
    }
    cpu.purge_cpus(op.m4);
    Ok(())
}

/// `LPTEA`: loads the address of the page-table entry for a virtual address.
///
/// The condition code is 0, or 1 if the tables above do not permit stores. It is 2 if the
/// register contains the address of an entry that has no page table, and 3 if the register
/// contains a program interruption code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` contains the virtual address. `m4` selects the address space.
fn load_page_table_entry_address(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let space = match op.m4.index() {
        0 => Space::PRIMARY,
        1 => Space::of_access_register(op.r2),
        2 => Space::SECONDARY,
        3 => Space::HOME,
        4 => Space::from(op.r2),
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    };
    let address = cpu.address_register(op.r2);
    let segment = match cpu.designation(space) {
        Ok(designation) if translation::is_real_space(designation.bits) => {
            return Err(ProgramCode::SPECIAL_OPERATION.into());
        }
        Ok(designation) => translation::segment(cpu, designation.bits, address),
        Err(fault) => Err(fault),
    };
    let (result, condition) = match segment {
        Ok(Segment::Table { entry, is_protected, .. }) => (entry, u8::from(is_protected)),
        Ok(Segment::Large { entry, page: Page { is_protected, .. } }) => {
            (entry | u64::from(is_protected) << 2, 2)
        }
        Err(Fault { code, place }) => match place {
            Place::Error => return Err(code.into()),
            Place::Segment(entry) | Place::Region(entry) => (entry, 2),
            _ => (code.0.into(), 3),
        },
    };
    cpu.set_register(op.r1, result);
    cpu.psw.condition = condition;
    Ok(())
}

/// The bits of the first operand of `PFMF` that must be zero. They include the bit for
/// a facility that this crate does not contain: to set a key without synchronization.
const FRAME_RESERVED: u32 = 0xFFFC_0901;
/// `PFMF` sets the storage keys.
const SET_KEY: u32 = 0x0002_0000;
/// `PFMF` writes zeros to the frame.
const CLEAR_FRAME: u32 = 0x0001_0000;

/// `PFMF`: sets the storage keys of a frame, and writes zeros to it. A frame has 4K bytes,
/// or it is the part of a segment from the given address to the end.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` selects the functions, and contains the key. `r2` contains
///   the address of the frame.
fn perform_frame_management(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let request: u32 = cpu.register(op.r1);
    let is_large = match request >> 12 & 7 {
        0 => false,
        1 => true,
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    };
    if request & FRAME_RESERVED != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    cpu.for_each_frame(op.r2, is_large, |cpu, absolute| {
        if request & SET_KEY != 0 {
            update_key(cpu, absolute, request as u8, (request >> 8) as u8)?;
        }
        if request & CLEAR_FRAME != 0 {
            cpu.storage().write(absolute, &[0; 0x1000])?;
        }
        Ok(())
    })
}
