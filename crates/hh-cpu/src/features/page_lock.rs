// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The `LKPG` instruction. A control program uses it to keep a page in main storage.

use crate::arch::{Arch, Esa390, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};
use crate::translation::{self, Fault, Place, Segment};

/// The lock of a page. All CPUs use the same bit in the page-table entry.
#[derive(Clone, Copy, Debug)]
pub struct PageLock;

impl<A: PageEntry> Feature<A> for PageLock {
    fn name(&self) -> &'static str {
        "page-lock"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB262), "LKPG", lock_page);
    }
}

/// An architecture in which a page-table entry contains a lock bit.
pub trait PageEntry: Arch {
    /// Returns the absolute address of the last byte of the page-table entry. This byte
    /// contains the lock bit. The entry itself can be invalid.
    ///
    /// - `cpu`: the CPU.
    /// - `designation`: the designation of the address space.
    /// - `address`: a virtual address in the page.
    fn lock_byte(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<u64, Fault>;
}

impl PageEntry for Esa390 {
    fn lock_byte(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<u64, Fault> {
        let (entry, _) = translation::page_entry_esa390(cpu, designation, address)?;
        Ok(cpu.absolute(entry) + 3)
    }
}

impl PageEntry for ZArch {
    fn lock_byte(cpu: &Cpu<Self>, designation: u64, address: u64) -> Result<u64, Fault> {
        // A real space and a large segment have no page table.
        let no_entry = |place| Fault { code: ProgramCode::PAGE_TRANSLATION, place };
        if translation::is_real_space(designation) {
            return Err(no_entry(Place::Space));
        }
        match translation::segment(cpu, designation, address)? {
            Segment::Table { entry, .. } => Ok(entry + 7),
            Segment::Large { entry, .. } => Err(no_entry(Place::Segment(entry))),
        }
    }
}

/// The bits of register 0 that must be zero.
const RESERVED: u32 = 0xFD00;
/// The bit of register 0 that locks the page. Otherwise, the instruction unlocks it.
const IS_LOCK_REQUEST: u32 = 0x0200;
/// The lock bit in the last byte of a page-table entry.
const LOCK: u8 = 1;
/// The instruction changed the lock bit.
const CHANGED: u8 = 0;
/// The page already had the requested state.
const NO_CHANGE: u8 = 1;
/// The tables do not contain the page.
const NO_PAGE: u8 = 3;

/// `LKPG`: locks or unlocks a page.
///
/// - `cpu`: the CPU that executes the instruction. Register 0 selects the function.
/// - `op`: the operands. `r2` contains a virtual address in the page. `r1` receives the
///   real address when the page becomes locked.
fn lock_page<A: PageEntry>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.require_translation()?;
    let request: u32 = cpu.register(Register::new(0));
    if request & RESERVED != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    cpu.psw.condition = match change_lock(cpu, op, request & IS_LOCK_REQUEST != 0) {
        Ok(true) => CHANGED,
        Ok(false) => NO_CHANGE,
        Err(Fault { code, place: Place::Error }) => return Err(code.into()),
        Err(_) => NO_PAGE,
    };
    Ok(())
}

/// Changes the lock bit of a page, and returns true if it had the other state.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: see [`lock_page`].
/// - `is_lock`: true to lock the page.
fn change_lock<A: PageEntry>(cpu: &mut Cpu<A>, op: Rre, is_lock: bool) -> Result<bool, Fault> {
    let at = cpu.register_operand(op.r2);
    let designation = cpu.designation(at.space)?;
    let byte = A::lock_byte(cpu, designation.bits, at.address)?;
    // The address is from a translation table, thus it can be larger than main storage.
    if byte >= cpu.storage().size() {
        return Err(ProgramCode::ADDRESSING.into());
    }
    let read = |cpu: &Cpu<A>| cpu.storage().load::<u8>(byte).map_err(|_| ProgramCode::ADDRESSING);
    if (read(cpu)? & LOCK != 0) == is_lock {
        return Ok(false);
    }
    // The page must be valid, but only if the instruction locks it.
    let real = if is_lock { Some(cpu.map_from_tables(at)?.real) } else { None };

    // A different CPU can change the bit at the same time. Only one CPU must get the
    // result that it changed the bit.
    let change = |entry| if is_lock { entry | LOCK } else { entry & !LOCK };
    let old = cpu.storage().update(byte, change).map_err(|_| ProgramCode::ADDRESSING)?;
    cpu.storage().keys().record_access(byte, A::KEY_BLOCK, true);
    let is_changed = (old & LOCK != 0) != is_lock;
    if let Some(real) = real.filter(|_| is_changed) {
        cpu.set_register(op.r1, real);
    }
    Ok(is_changed)
}
