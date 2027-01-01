// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and dat.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that a control program uses to manage address translation.

use super::handlers::{compare_and_swap_and_purge, load_real_address};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::RrfA;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::program::{ProgramCode, Trap};
use crate::space::Space;
use crate::translation::LOCAL;

/// The IPTE-range facility: one `IPTE` changes consecutive entries.
const RANGE: u16 = 13;

/// The instructions that manage address translation in all architectures.
#[derive(Clone, Copy, Debug)]
pub struct AddressTranslation;

impl<A: Arch> Feature<A> for AddressTranslation {
    fn name(&self) -> &'static str {
        "address-translation"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xB1), "LRA", load_real_address::<A, false, false>);
        set.add(Two(0xB221), "IPTE", invalidate_page_table_entry);
    }
}

/// The instruction that changes a table entry, and then deletes the saved results of
/// address translation in all CPUs. S/370 does not have it.
#[derive(Clone, Copy, Debug)]
pub struct BroadcastPurging;

impl<A: Arch> Feature<A> for BroadcastPurging {
    fn name(&self) -> &'static str {
        "broadcast-purging"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB250), "CSP", compare_and_swap_and_purge::<A, u32>);
    }
}

/// A facility that adds no instructions. It changes the function of instructions or
/// interruptions that other features contain, and those examine the facility bit.
///
/// - `BIT`: the facility bit.
#[derive(Clone, Copy, Debug)]
pub struct FacilityOption<const BIT: u16>(pub(super) &'static str);

/// `IPTE` can change more than one entry.
pub const IPTE_RANGE: FacilityOption<RANGE> = FacilityOption("ipte-range");
/// `IPTE` and `IDTE` can delete the saved results in one CPU only.
pub const LOCAL_PURGING: FacilityOption<LOCAL> = FacilityOption("local-purging");
/// An interruption for address translation tells if the access was a fetch or a store.
pub const ACCESS_INDICATION: FacilityOption<75> = FacilityOption("access-indication");

impl<A: Arch, const BIT: u16> Feature<A> for FacilityOption<BIT> {
    fn name(&self) -> &'static str {
        self.0
    }

    fn facilities(&self) -> &'static [u16] {
        &[BIT]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-translation"]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// `IPTE`: makes page-table entries invalid, and deletes the saved results of address
/// translation.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the address of the page table, and `r2` contains
///   a virtual address. `r3` contains the number of more entries.
fn invalidate_page_table_entry<A: Arch>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (table, mut address): (u64, u64) = (cpu.register(op.r1), cpu.register(op.r2));
    let is_range = op.r3.index() != 0 && cpu.instructions().has_facility(RANGE);
    let more: u8 = if is_range { cpu.register(op.r3) } else { 0 };
    // All entries must be in one page table.
    if (address >> 12 & 0xFF) + u64::from(more) > 0xFF {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    for _ in 0..=more {
        let (byte, bit) = A::invalid_page_bit(cpu.control[0], table, address)?;
        cpu.update(Space::REAL.at(byte), |entry| entry | bit)?;
        address = address.wrapping_add(0x1000);
    }
    if is_range {
        cpu.set_address_register(op.r2, address);
        let count: u32 = cpu.register(op.r3);
        cpu.set_register(op.r3, count | 0xFF);
    }
    cpu.purge_cpus(op.m4);
    Ok(())
}
