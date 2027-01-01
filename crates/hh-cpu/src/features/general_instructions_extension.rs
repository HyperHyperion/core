// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Translated to Rust from general3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The general-instructions-extension facility: branches that compare, relative
//! storage operands, and operations on selected bits.

use super::handlers::{
    change_storage, compare_and_branch, compare_and_trap, multiply, multiply_single, no_operation,
    rotate_then_combine, rotate_then_insert, store_relative,
};
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{RieA, RieB, RieC, Ril, RilB, Ris, RrfC, Rrs, Rsy, Rxy, Sil, immediate};
use crate::instruction_set::Opcode::{Nibble, Six, Two};
use crate::instruction_set::{Handler, Installer};
use crate::operand::{Extend, Operand};
use crate::operation::{
    add, add_logical, calculate, compare, compare_logical, load, load_and_test, replace, test,
};
use crate::program::Trap;

/// The general-instructions-extension facility.
#[derive(Clone, Copy, Debug)]
pub struct GeneralInstructionsExtension;

/// The type of the architecture, for shorter lines.
type A = ZArch;

impl Feature<ZArch> for GeneralInstructionsExtension {
    fn name(&self) -> &'static str {
        "general-instructions-extension"
    }

    fn facilities(&self) -> &'static [u16] {
        &[34]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture", "long-displacement"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        install_comparisons(set);
        install_relative_operands(set);

        // Immediate operands.
        set.add(Six(0xEB, 0x6A), "ASI", change_storage::<A, u32>(add));
        set.add(Six(0xEB, 0x6E), "ALSI", change_storage::<A, u32>(add_logical));
        set.add(Six(0xEB, 0x7A), "AGSI", change_storage::<A, u64>(add));
        set.add(Six(0xEB, 0x7E), "ALGSI", change_storage::<A, u64>(add_logical));
        set.add(Two(0xE544), "MVHHI", store_immediate::<u16>);
        set.add(Two(0xE548), "MVGHI", store_immediate::<u64>);
        set.add(Two(0xE54C), "MVHI", store_immediate::<u32>);
        set.add(Nibble(0xC2, 0x0), "MSGFI", replace::<A, Ril, u64, i32>(multiply_single));
        set.add(Nibble(0xC2, 0x1), "MSFI", replace::<A, Ril, u32, i32>(multiply_single));

        // Operands in storage.
        set.add(Six(0xE3, 0x32), "LTGF", calculate::<A, Rxy, u64, i32>(load_and_test));
        set.add(Six(0xE3, 0x34), "CGH", test::<A, Rxy, u64, i16>(compare));
        set.add(Six(0xE3, 0x5C), "MFY", multiply::<A, Rxy>);
        set.add(Six(0xE3, 0x7C), "MHY", replace::<A, Rxy, u32, i16>(multiply_single));

        // Selected bits.
        set.add(Six(0xEC, 0x54), "RNSBG", rotate_then_combine(|first, second| first & second));
        set.add(Six(0xEC, 0x55), "RISBG", rotate_then_insert::<A, u64, true>);
        set.add(Six(0xEC, 0x56), "ROSBG", rotate_then_combine(|first, second| first | second));
        set.add(Six(0xEC, 0x57), "RXSBG", rotate_then_combine(|first, second| first ^ second));

        // Information about the cache.
        set.add(Six(0xEB, 0x4C), "ECAG", extract_cpu_attribute);
        set.add(Six(0xE3, 0x36), "PFD", no_operation::<A, Rxy>);
        set.add(Nibble(0xC6, 0x2), "PFDRL", no_operation::<A, Ril>);
    }
}

/// Adds the instructions that compare, and then branch or cause an exception.
///
/// - `set`: the installer.
fn install_comparisons(set: &mut Installer<A>) {
    // Branches. The second operand is in a register or in the instruction.
    set.add(Six(0xEC, 0x76), "CRJ", compare_and_branch::<A, RieB, u32, u32>(compare));
    set.add(Six(0xEC, 0x77), "CLRJ", compare_and_branch::<A, RieB, u32, u32>(compare_logical));
    set.add(Six(0xEC, 0x64), "CGRJ", compare_and_branch::<A, RieB, u64, u64>(compare));
    set.add(Six(0xEC, 0x65), "CLGRJ", compare_and_branch::<A, RieB, u64, u64>(compare_logical));
    set.add(Six(0xEC, 0xF6), "CRB", compare_and_branch::<A, Rrs, u32, u32>(compare));
    set.add(Six(0xEC, 0xF7), "CLRB", compare_and_branch::<A, Rrs, u32, u32>(compare_logical));
    set.add(Six(0xEC, 0xE4), "CGRB", compare_and_branch::<A, Rrs, u64, u64>(compare));
    set.add(Six(0xEC, 0xE5), "CLGRB", compare_and_branch::<A, Rrs, u64, u64>(compare_logical));
    set.add(Six(0xEC, 0x7E), "CIJ", compare_and_branch::<A, RieC, u32, i8>(compare));
    set.add(Six(0xEC, 0x7F), "CLIJ", compare_and_branch::<A, RieC, u32, u8>(compare_logical));
    set.add(Six(0xEC, 0x7C), "CGIJ", compare_and_branch::<A, RieC, u64, i8>(compare));
    set.add(Six(0xEC, 0x7D), "CLGIJ", compare_and_branch::<A, RieC, u64, u8>(compare_logical));
    set.add(Six(0xEC, 0xFE), "CIB", compare_and_branch::<A, Ris, u32, i8>(compare));
    set.add(Six(0xEC, 0xFF), "CLIB", compare_and_branch::<A, Ris, u32, u8>(compare_logical));
    set.add(Six(0xEC, 0xFC), "CGIB", compare_and_branch::<A, Ris, u64, i8>(compare));
    set.add(Six(0xEC, 0xFD), "CLGIB", compare_and_branch::<A, Ris, u64, u8>(compare_logical));

    // Exceptions.
    set.add(Two(0xB972), "CRT", compare_and_trap::<A, RrfC, u32, u32>(compare));
    set.add(Two(0xB973), "CLRT", compare_and_trap::<A, RrfC, u32, u32>(compare_logical));
    set.add(Two(0xB960), "CGRT", compare_and_trap::<A, RrfC, u64, u64>(compare));
    set.add(Two(0xB961), "CLGRT", compare_and_trap::<A, RrfC, u64, u64>(compare_logical));
    set.add(Six(0xEC, 0x72), "CIT", compare_and_trap::<A, RieA, u32, i16>(compare));
    set.add(Six(0xEC, 0x73), "CLFIT", compare_and_trap::<A, RieA, u32, u16>(compare_logical));
    set.add(Six(0xEC, 0x70), "CGIT", compare_and_trap::<A, RieA, u64, i16>(compare));
    set.add(Six(0xEC, 0x71), "CLGIT", compare_and_trap::<A, RieA, u64, u16>(compare_logical));

    // Storage with an immediate operand.
    set.add(Two(0xE554), "CHHSI", test_storage::<i16, i16>(compare));
    set.add(Two(0xE558), "CGHSI", test_storage::<u64, i16>(compare));
    set.add(Two(0xE55C), "CHSI", test_storage::<i32, i16>(compare));
    set.add(Two(0xE555), "CLHHSI", test_storage::<u16, u16>(compare_logical));
    set.add(Two(0xE559), "CLGHSI", test_storage::<u64, u16>(compare_logical));
    set.add(Two(0xE55D), "CLFHSI", test_storage::<u32, u16>(compare_logical));
}

/// Adds the instructions with a storage operand at an address relative to the
/// instruction.
///
/// - `set`: the installer.
fn install_relative_operands(set: &mut Installer<A>) {
    set.add(Nibble(0xC4, 0xD), "LRL", load::<A, RilB, u32, u32>());
    set.add(Nibble(0xC4, 0x8), "LGRL", load::<A, RilB, u64, u64>());
    set.add(Nibble(0xC4, 0xC), "LGFRL", load::<A, RilB, u64, i32>());
    set.add(Nibble(0xC4, 0xE), "LLGFRL", load::<A, RilB, u64, u32>());
    set.add(Nibble(0xC4, 0x5), "LHRL", load::<A, RilB, u32, i16>());
    set.add(Nibble(0xC4, 0x4), "LGHRL", load::<A, RilB, u64, i16>());
    set.add(Nibble(0xC4, 0x2), "LLHRL", load::<A, RilB, u32, u16>());
    set.add(Nibble(0xC4, 0x6), "LLGHRL", load::<A, RilB, u64, u16>());
    set.add(Nibble(0xC4, 0x7), "STHRL", store_relative::<A, u16>);
    set.add(Nibble(0xC4, 0xF), "STRL", store_relative::<A, u32>);
    set.add(Nibble(0xC4, 0xB), "STGRL", store_relative::<A, u64>);

    set.add(Nibble(0xC6, 0xD), "CRL", test::<A, RilB, u32, u32>(compare));
    set.add(Nibble(0xC6, 0x8), "CGRL", test::<A, RilB, u64, u64>(compare));
    set.add(Nibble(0xC6, 0xC), "CGFRL", test::<A, RilB, u64, i32>(compare));
    set.add(Nibble(0xC6, 0x5), "CHRL", test::<A, RilB, u32, i16>(compare));
    set.add(Nibble(0xC6, 0x4), "CGHRL", test::<A, RilB, u64, i16>(compare));
    set.add(Nibble(0xC6, 0xF), "CLRL", test::<A, RilB, u32, u32>(compare_logical));
    set.add(Nibble(0xC6, 0xA), "CLGRL", test::<A, RilB, u64, u64>(compare_logical));
    set.add(Nibble(0xC6, 0xE), "CLGFRL", test::<A, RilB, u64, u32>(compare_logical));
    set.add(Nibble(0xC6, 0x7), "CLHRL", test::<A, RilB, u32, u16>(compare_logical));
    set.add(Nibble(0xC6, 0x6), "CLGHRL", test::<A, RilB, u64, u16>(compare_logical));
}

/// `MVHI`, `MVHHI`, `MVGHI`: stores a signed immediate operand.
///
/// - `M`: the type of the storage operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_immediate<M: Operand>(cpu: &mut Cpu<A>, op: Sil) -> Result<(), Trap> {
    cpu.store(cpu.operand(op.a1), immediate::<M>(op.i2))
}

/// Makes a handler that compares a storage operand with an immediate operand:
/// `CHSI`, `CLGHSI` and others.
///
/// - `M`: the type of the storage operand.
/// - `I`: the type of the immediate operand.
/// - `comparison`: returns the condition code for the two operands.
fn test_storage<M: Extend<u64>, I: Extend<u64>>(
    comparison: impl Fn(u64, u64) -> u8 + Copy + 'static,
) -> impl Handler<A, Sil> {
    move |cpu: &mut Cpu<A>, op: Sil| {
        let first = cpu.fetch::<M>(cpu.operand(op.a1))?.extend();
        cpu.psw.condition = comparison(first, immediate::<I>(op.i2).extend());
        Ok(())
    }
}

/// The number of bytes in a cache line. The program sees one cache level, which the
/// CPU does not share.
const CACHE_LINE: u64 = 256;
/// The number of bytes in the cache.
const CACHE_SIZE: u64 = CACHE_LINE * 2048;

/// `ECAG`: writes information about the cache to a register. The address selects the
/// information.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn extract_cpu_attribute(cpu: &mut Cpu<A>, op: Rsy) -> Result<(), Trap> {
    let selector = cpu.address(op.a2) & 0xFF_FFFF;
    let (attribute, level) = (selector >> 4, selector >> 1 & 7);
    let value = match (attribute, level) {
        // The topology: only level 0 exists, and it belongs to this CPU.
        (0, _) => 0x0400_0000_0000_0000,
        (1, 0) => CACHE_LINE,
        (2, 0) => CACHE_SIZE,
        _ => u64::MAX,
    };
    cpu.set_register(op.r1, value);
    Ok(())
}
