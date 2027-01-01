// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Translated to Rust from general3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The functions of facility bit 45. Each group of instructions is a feature:
//!
//! - [`DistinctOperands`]: the result goes to a third register.
//! - [`HighWords`]: operations on the high half of a register.
//! - [`LoadStoreOnCondition`]: loads and stores that depend on the condition code.
//! - [`PopulationCount`]: counts bits that are one.
//! - [`InterlockedAccess1`]: changes to storage as one interlocked operation. This
//!   feature needs the others, and reports the facility bit.

use super::handlers::{
    count_down, load_and_change, load_on_condition, rotate_then_insert, shift, shift_signed,
    store_on_condition,
};
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{RieD, Ril, Rre, RrfA, RrfC, Rsy, Rxy, SecondOperand, Ssf};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, Six, Two};
use crate::operand::{HighWord, Operand, Word};
use crate::operation::{
    add, add_logical, and, calculate, compare, compare_logical, load, or, replace, shift_left,
    shift_right, subtract, subtract_logical, test, xor,
};
use crate::program::Trap;

/// The type of the architecture, for shorter lines.
type A = ZArch;

/// The distinct-operands facility.
#[derive(Clone, Copy, Debug)]
pub struct DistinctOperands;

impl Feature<ZArch> for DistinctOperands {
    fn name(&self) -> &'static str {
        "distinct-operands"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9F4), "NRK", calculate::<A, RrfA, u32, u32>(and));
        set.add(Two(0xB9E4), "NGRK", calculate::<A, RrfA, u64, u64>(and));
        set.add(Two(0xB9F6), "ORK", calculate::<A, RrfA, u32, u32>(or));
        set.add(Two(0xB9E6), "OGRK", calculate::<A, RrfA, u64, u64>(or));
        set.add(Two(0xB9F7), "XRK", calculate::<A, RrfA, u32, u32>(xor));
        set.add(Two(0xB9E7), "XGRK", calculate::<A, RrfA, u64, u64>(xor));
        set.add(Two(0xB9F8), "ARK", calculate::<A, RrfA, u32, u32>(add));
        set.add(Two(0xB9E8), "AGRK", calculate::<A, RrfA, u64, u64>(add));
        set.add(Two(0xB9F9), "SRK", calculate::<A, RrfA, u32, u32>(subtract));
        set.add(Two(0xB9E9), "SGRK", calculate::<A, RrfA, u64, u64>(subtract));
        set.add(Two(0xB9FA), "ALRK", calculate::<A, RrfA, u32, u32>(add_logical));
        set.add(Two(0xB9EA), "ALGRK", calculate::<A, RrfA, u64, u64>(add_logical));
        set.add(Two(0xB9FB), "SLRK", calculate::<A, RrfA, u32, u32>(subtract_logical));
        set.add(Two(0xB9EB), "SLGRK", calculate::<A, RrfA, u64, u64>(subtract_logical));

        set.add(Six(0xEC, 0xD8), "AHIK", calculate::<A, RieD, u32, i16>(add));
        set.add(Six(0xEC, 0xD9), "AGHIK", calculate::<A, RieD, u64, i16>(add));
        set.add(Six(0xEC, 0xDA), "ALHSIK", calculate::<A, RieD, u32, i16>(add_logical));
        set.add(Six(0xEC, 0xDB), "ALGHSIK", calculate::<A, RieD, u64, i16>(add_logical));

        set.add(Six(0xEB, 0xDC), "SRAK", shift_signed::<A, u32>(shift_right));
        set.add(Six(0xEB, 0xDD), "SLAK", shift_signed::<A, u32>(shift_left));
        set.add(Six(0xEB, 0xDE), "SRLK", shift::<A, u32>(|value, count| value >> count));
        set.add(Six(0xEB, 0xDF), "SLLK", shift::<A, u32>(|value, count| value << count));
    }
}

/// The high-word facility.
#[derive(Clone, Copy, Debug)]
pub struct HighWords;

impl Feature<ZArch> for HighWords {
    fn name(&self) -> &'static str {
        "high-word"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        // The first and the second operand are in the high half. The third operand is
        // in the high half for `HHHR`, and in the low half for `HHLR`.
        set.add(Two(0xB9C8), "AHHHR", calculate::<A, RrfA, HighWord, HighWord>(add));
        set.add(Two(0xB9D8), "AHHLR", calculate::<A, RrfA, HighWord, u32>(add));
        set.add(Two(0xB9C9), "SHHHR", calculate::<A, RrfA, HighWord, HighWord>(subtract));
        set.add(Two(0xB9D9), "SHHLR", calculate::<A, RrfA, HighWord, u32>(subtract));
        set.add(Two(0xB9CA), "ALHHHR", calculate::<A, RrfA, HighWord, HighWord>(add_logical));
        set.add(Two(0xB9DA), "ALHHLR", calculate::<A, RrfA, HighWord, u32>(add_logical));
        set.add(Two(0xB9CB), "SLHHHR", calculate::<A, RrfA, HighWord, HighWord>(subtract_logical));
        set.add(Two(0xB9DB), "SLHHLR", calculate::<A, RrfA, HighWord, u32>(subtract_logical));
        set.add(Two(0xB9CD), "CHHR", test::<A, Rre, HighWord, HighWord>(compare));
        set.add(Two(0xB9DD), "CHLR", test::<A, Rre, HighWord, u32>(compare));
        set.add(Two(0xB9CF), "CLHHR", test::<A, Rre, HighWord, HighWord>(compare_logical));
        set.add(Two(0xB9DF), "CLHLR", test::<A, Rre, HighWord, u32>(compare_logical));

        set.add(Nibble(0xCC, 0x6), "BRCTH", branch_relative_on_count_high);
        set.add(Nibble(0xCC, 0x8), "AIH", calculate::<A, Ril, HighWord, u32>(add));
        set.add(Nibble(0xCC, 0xA), "ALSIH", calculate::<A, Ril, HighWord, u32>(add_logical));
        set.add(
            Nibble(0xCC, 0xB),
            "ALSIHN",
            replace::<A, Ril, HighWord, u32>(|first, second| add_logical(first, second).value),
        );
        set.add(Nibble(0xCC, 0xD), "CIH", test::<A, Ril, HighWord, u32>(compare));
        set.add(Nibble(0xCC, 0xF), "CLIH", test::<A, Ril, HighWord, u32>(compare_logical));

        set.add(Six(0xE3, 0xC0), "LBH", load::<A, Rxy, HighWord, i8>());
        set.add(Six(0xE3, 0xC2), "LLCH", load::<A, Rxy, HighWord, u8>());
        set.add(Six(0xE3, 0xC4), "LHH", load::<A, Rxy, HighWord, i16>());
        set.add(Six(0xE3, 0xC6), "LLHH", load::<A, Rxy, HighWord, u16>());
        set.add(Six(0xE3, 0xCA), "LFH", load::<A, Rxy, HighWord, u32>());
        set.add(Six(0xE3, 0xC3), "STCH", store_high::<u8>);
        set.add(Six(0xE3, 0xC7), "STHH", store_high::<u16>);
        set.add(Six(0xE3, 0xCB), "STFH", store_high::<u32>);
        set.add(Six(0xE3, 0xCD), "CHF", test::<A, Rxy, HighWord, u32>(compare));
        set.add(Six(0xE3, 0xCF), "CLHF", test::<A, Rxy, HighWord, u32>(compare_logical));
        set.add(Six(0xEC, 0x5D), "RISBHG", rotate_then_insert::<A, HighWord, false>);
        set.add(Six(0xEC, 0x51), "RISBLG", rotate_then_insert::<A, u32, false>);
    }
}

/// `BRCTH`: subtracts one from the high half of a register, and branches if the
/// result is not zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_relative_on_count_high(cpu: &mut Cpu<A>, op: Ril) -> Result<(), Trap> {
    if count_down::<A, HighWord>(cpu, op.r1) {
        cpu.branch_relative(op.i2);
    }
    Ok(())
}

/// `STCH`, `STHH`, `STFH`: stores the low part of the high half of a register.
///
/// - `M`: the type that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_high<M: Operand>(cpu: &mut Cpu<A>, op: Rxy) -> Result<(), Trap> {
    let HighWord(high) = cpu.register(op.r1);
    cpu.store(cpu.address(op.a2), M::from_bits(high.into()))
}

/// The load/store-on-condition facility 1.
#[derive(Clone, Copy, Debug)]
pub struct LoadStoreOnCondition;

impl Feature<ZArch> for LoadStoreOnCondition {
    fn name(&self) -> &'static str {
        "load-store-on-condition"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9F2), "LOCR", load_on_condition::<A, RrfC, u32, u32>);
        set.add(Two(0xB9E2), "LOCGR", load_on_condition::<A, RrfC, u64, u64>);
        set.add(Six(0xEB, 0xF2), "LOC", load_on_condition::<A, Rsy, u32, u32>);
        set.add(Six(0xEB, 0xE2), "LOCG", load_on_condition::<A, Rsy, u64, u64>);
        set.add(Six(0xEB, 0xF3), "STOC", store_on_condition::<A, u32>);
        set.add(Six(0xEB, 0xE3), "STOCG", store_on_condition::<A, u64>);
    }
}

/// The population-count facility.
#[derive(Clone, Copy, Debug)]
pub struct PopulationCount;

impl Feature<ZArch> for PopulationCount {
    fn name(&self) -> &'static str {
        "population-count"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9E1), "POPCNT", population_count);
    }
}

/// `POPCNT`: counts the bits that are one in each byte of a register. With the
/// miscellaneous-instruction-extensions facility 3, the mask can select one count for
/// the full register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn population_count(cpu: &mut Cpu<A>, op: RrfC) -> Result<(), Trap> {
    let value: u64 = op.second(cpu)?;
    let counts = if op.m3.number() & 8 != 0 && cpu.instructions().has_facility(61) {
        u64::from(value.count_ones())
    } else {
        u64::from_be_bytes(value.to_be_bytes().map(|byte| byte.count_ones() as u8))
    };
    cpu.set_register(op.r1, counts);
    cpu.psw.condition = u8::from(counts != 0);
    Ok(())
}

/// Interlocked-access facility 1.
#[derive(Clone, Copy, Debug)]
pub struct InterlockedAccess1;

impl Feature<ZArch> for InterlockedAccess1 {
    fn name(&self) -> &'static str {
        "interlocked-access-1"
    }

    fn facilities(&self) -> &'static [u16] {
        &[45]
    }

    fn requires(&self) -> &'static [&'static str] {
        // The facility bit reports the functions of all these features.
        &["distinct-operands", "high-word", "load-store-on-condition", "population-count"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xEB, 0xF8), "LAA", load_and_change::<A, u32>(add));
        set.add(Six(0xEB, 0xE8), "LAAG", load_and_change::<A, u64>(add));
        set.add(Six(0xEB, 0xFA), "LAAL", load_and_change::<A, u32>(add_logical));
        set.add(Six(0xEB, 0xEA), "LAALG", load_and_change::<A, u64>(add_logical));
        set.add(Six(0xEB, 0xF4), "LAN", load_and_change::<A, u32>(and));
        set.add(Six(0xEB, 0xE4), "LANG", load_and_change::<A, u64>(and));
        set.add(Six(0xEB, 0xF6), "LAO", load_and_change::<A, u32>(or));
        set.add(Six(0xEB, 0xE6), "LAOG", load_and_change::<A, u64>(or));
        set.add(Six(0xEB, 0xF7), "LAX", load_and_change::<A, u32>(xor));
        set.add(Six(0xEB, 0xE7), "LAXG", load_and_change::<A, u64>(xor));
        set.add(Nibble(0xC8, 0x4), "LPD", load_pair_disjoint::<u32>);
        set.add(Nibble(0xC8, 0x5), "LPDG", load_pair_disjoint::<u64>);
    }
}

/// `LPD`, `LPDG`: loads two registers from two storage operands. Condition code 3
/// tells the program that an operand changed between the two accesses.
///
/// - `W`: the type of the operands.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the even register.
fn load_pair_disjoint<W: Word>(cpu: &mut Cpu<A>, op: Ssf) -> Result<(), Trap> {
    cpu.require_even(op.r3)?;
    let (first, second) = (cpu.address(op.a1), cpu.address(op.a2));
    let values: (W, W) = (cpu.fetch(first)?, cpu.fetch(second)?);
    let again = (cpu.fetch(first)?, cpu.fetch(second)?);
    cpu.set_register(op.r3, values.0);
    cpu.set_register(op.r3.next(), values.1);
    cpu.psw.condition = if values == again { 0 } else { 3 };
    Ok(())
}
