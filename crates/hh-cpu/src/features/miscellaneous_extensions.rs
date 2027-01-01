// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general3.c, esame.c and general1.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The miscellaneous-instruction-extensions facilities 1 to 4.

use super::handlers::{
    compare_and_trap, is_selected, load_and_trap, multiply_long, multiply_registers,
    multiply_single, no_operation, rotate_then_insert, select,
};
use crate::access::{Access, Overlap};
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{I, Register, Rre, RrfA, RrfC, Rsy, Rxy, Sse};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Six, Two};
use crate::operand::HighWord;
use crate::operand::Word;
use crate::operation::{
    Outcome, add, and, calculate, compare_logical, multiply, or, replace, subtract, xor,
};
use crate::program::Trap;

/// The type of the architecture, for shorter lines.
type A = ZArch;

/// The miscellaneous-instruction-extensions facility 1, with the execution-hint,
/// load-and-trap and processor-assist facilities. They have one facility bit.
#[derive(Clone, Copy, Debug)]
pub struct MiscellaneousExtensions1;

impl Feature<ZArch> for MiscellaneousExtensions1 {
    fn name(&self) -> &'static str {
        "miscellaneous-instruction-extensions-1"
    }

    fn facilities(&self) -> &'static [u16] {
        &[49]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["general-instructions-extension", "high-word"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xEC, 0x59), "RISBGN", rotate_then_insert::<A, u64, false>);
        set.add(Six(0xEB, 0x23), "CLT", compare_and_trap::<A, Rsy, u32, u32>(compare_logical));
        set.add(Six(0xEB, 0x2B), "CLGT", compare_and_trap::<A, Rsy, u64, u64>(compare_logical));

        set.add(Six(0xE3, 0x9F), "LAT", load_and_trap::<A, u32, u32>(|value| value));
        set.add(Six(0xE3, 0x85), "LGAT", load_and_trap::<A, u64, u64>(|value| value));
        set.add(Six(0xE3, 0xC8), "LFHAT", load_and_trap::<A, HighWord, u32>(|value| value));
        set.add(Six(0xE3, 0x9D), "LLGFAT", load_and_trap::<A, u64, u32>(|value| value));
        set.add(
            Six(0xE3, 0x9C),
            "LLGTAT",
            load_and_trap::<A, u64, u32>(|value| value & 0x7FFF_FFFF),
        );

        set.add(One(0xC5), "BPRP", no_operation::<A, I>);
        set.add(One(0xC7), "BPP", no_operation::<A, I>);
        set.add(Two(0xB2FA), "NIAI", no_operation::<A, I>);
        set.add(Two(0xB2E8), "PPA", no_operation::<A, RrfC>);
    }
}

/// The miscellaneous-instruction-extensions facility 2.
#[derive(Clone, Copy, Debug)]
pub struct MiscellaneousExtensions2;

impl Feature<ZArch> for MiscellaneousExtensions2 {
    fn name(&self) -> &'static str {
        "miscellaneous-instruction-extensions-2"
    }

    fn facilities(&self) -> &'static [u16] {
        &[58]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xE3, 0x38), "AGH", calculate::<A, Rxy, u64, i16>(add));
        set.add(Six(0xE3, 0x39), "SGH", calculate::<A, Rxy, u64, i16>(subtract));
        set.add(Six(0xE3, 0x3C), "MGH", replace::<A, Rxy, u64, i16>(multiply_single));
        set.add(Six(0xE3, 0x84), "MG", multiply_long::<A, Rxy>);
        set.add(Two(0xB9EC), "MGRK", multiply_registers);
        set.add(Two(0xB9FD), "MSRKC", calculate::<A, RrfA, u32, u32>(multiply));
        set.add(Two(0xB9ED), "MSGRKC", calculate::<A, RrfA, u64, u64>(multiply));
        set.add(Six(0xE3, 0x53), "MSC", calculate::<A, Rxy, u32, u32>(multiply));
        set.add(Six(0xE3, 0x83), "MSGC", calculate::<A, Rxy, u64, u64>(multiply));
        set.add(Six(0xE3, 0x47), "BIC", branch_indirect_on_condition);
    }
}

/// `BIC`: branches to the address in storage if the mask selects the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the mask.
fn branch_indirect_on_condition(cpu: &mut Cpu<A>, op: Rxy) -> Result<(), Trap> {
    if is_selected(cpu, op.r1) {
        let target = cpu.fetch(cpu.operand(op.a2))?;
        cpu.branch(target);
    }
    Ok(())
}

/// The miscellaneous-instruction-extensions facility 3.
#[derive(Clone, Copy, Debug)]
pub struct MiscellaneousExtensions3;

/// Adds the 32-bit and the 64-bit instruction of one bit operation.
///
/// - `set`: the installer.
/// - `codes`: the two operation codes.
/// - `names`: the two mnemonics.
/// - `operation`: the operation, as a closure with two parameters.
macro_rules! bit_operation {
    ($set:ident, $codes:expr, $names:expr, $operation:expr) => {
        $set.add(Two($codes.0), $names.0, calculate::<A, RrfA, u32, u32>($operation));
        $set.add(Two($codes.1), $names.1, calculate::<A, RrfA, u64, u64>($operation));
    };
}

impl Feature<ZArch> for MiscellaneousExtensions3 {
    fn name(&self) -> &'static str {
        "miscellaneous-instruction-extensions-3"
    }

    fn facilities(&self) -> &'static [u16] {
        &[61]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["high-word", "population-count"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        // An operation that inverts its result.
        fn inverted<W: Word>(outcome: Outcome<W>) -> Outcome<W> {
            xor(outcome.value, W::from_bits(u64::MAX))
        }
        bit_operation!(set, (0xB974, 0xB964), ("NNRK", "NNGRK"), |a, b| inverted(and(a, b)));
        bit_operation!(set, (0xB976, 0xB966), ("NORK", "NOGRK"), |a, b| inverted(or(a, b)));
        bit_operation!(set, (0xB977, 0xB967), ("NXRK", "NXGRK"), |a, b| inverted(xor(a, b)));
        bit_operation!(set, (0xB975, 0xB965), ("OCRK", "OCGRK"), |a, b| or(a, b.not()));
        bit_operation!(set, (0xB9F5, 0xB9E5), ("NCRK", "NCGRK"), |a, b| and(a, b.not()));

        set.add(Two(0xB9F0), "SELR", select::<A, u32>);
        set.add(Two(0xB9E3), "SELGR", select::<A, u64>);
        set.add(Two(0xB9C0), "SELFHR", select::<A, HighWord>);
        set.add(Two(0xE50A), "MVCRL", move_right_to_left);
    }
}

/// `MVCRL`: copies bytes, one at a time from right to left. The low byte of register
/// 0 contains the number of bytes minus one.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn move_right_to_left(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    let length = u64::from(cpu.register::<u8>(Register::new(0))) + 1;
    let from = cpu.span(cpu.operand(op.a2), length, Access::Fetch)?;
    let to = cpu.span(cpu.operand(op.a1), length, Access::Store)?;
    // The sequence is from right to left. Thus exchange the operands.
    if Overlap::new(&from, &to, length) != Overlap::None {
        // A store changes source bytes that the instruction did not read.
        let storage = cpu.storage();
        for offset in (0..length).rev() {
            storage.store(to.at(offset), storage.load::<u8>(from.at(offset))?)?;
        }
        return Ok(());
    }
    let mut buffer = [0; 256];
    let bytes = &mut buffer[..length as usize];
    cpu.read_span(from, bytes)?;
    cpu.write_span(to, bytes)
}

/// The miscellaneous-instruction-extensions facility 4.
#[derive(Clone, Copy, Debug)]
pub struct MiscellaneousExtensions4;

impl Feature<ZArch> for MiscellaneousExtensions4 {
    fn name(&self) -> &'static str {
        "miscellaneous-instruction-extensions-4"
    }

    fn facilities(&self) -> &'static [u16] {
        &[84]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(
            Two(0xB968),
            "CLZG",
            replace::<A, Rre, u64, u64>(|_, value| value.leading_zeros().into()),
        );
        set.add(
            Two(0xB969),
            "CTZG",
            replace::<A, Rre, u64, u64>(|_, value| value.trailing_zeros().into()),
        );
        set.add(Two(0xB96C), "BEXTG", replace::<A, RrfA, u64, u64>(extract_bits));
        set.add(Two(0xB96D), "BDEPG", replace::<A, RrfA, u64, u64>(deposit_bits));

        set.add(Six(0xE3, 0x60), "LXAB", load_indexed_address::<0, true>);
        set.add(Six(0xE3, 0x62), "LXAH", load_indexed_address::<1, true>);
        set.add(Six(0xE3, 0x64), "LXAF", load_indexed_address::<2, true>);
        set.add(Six(0xE3, 0x66), "LXAG", load_indexed_address::<3, true>);
        set.add(Six(0xE3, 0x68), "LXAQ", load_indexed_address::<4, true>);
        set.add(Six(0xE3, 0x61), "LLXAB", load_indexed_address::<0, false>);
        set.add(Six(0xE3, 0x63), "LLXAH", load_indexed_address::<1, false>);
        set.add(Six(0xE3, 0x65), "LLXAF", load_indexed_address::<2, false>);
        set.add(Six(0xE3, 0x67), "LLXAG", load_indexed_address::<3, false>);
        set.add(Six(0xE3, 0x69), "LLXAQ", load_indexed_address::<4, false>);
    }
}

/// Returns the bits of a mask that are one, from left to right.
///
/// - `mask`: the mask.
fn ones(mut mask: u64) -> impl Iterator<Item = u64> {
    std::iter::from_fn(move || {
        let first = (1_u64 << 63).checked_shr(mask.leading_zeros())?;
        mask ^= first;
        Some(first)
    })
}

/// `BEXTG`: collects the bits that the mask selects at the left of the result.
///
/// - `value`: the number that contains the bits.
/// - `mask`: the mask.
fn extract_bits(value: u64, mask: u64) -> u64 {
    let targets = (0..64).map(|position| 1 << 63 >> position);
    ones(mask).zip(targets).filter(|&(one, _)| value & one != 0).map(|(_, target)| target).sum()
}

/// `BDEPG`: puts the left bits of a number into the places that the mask selects.
///
/// - `value`: the number.
/// - `mask`: the mask.
fn deposit_bits(value: u64, mask: u64) -> u64 {
    let sources = (0..64).map(|position| 1 << 63 >> position);
    ones(mask).zip(sources).filter(|&(_, source)| value & source != 0).map(|(one, _)| one).sum()
}

/// `LXAB`, `LLXAG` and others: calculates the address of an array element. The index
/// has 32 bits, and the displacement is a part of the index.
///
/// - `SHIFT`: the power of two that is the size of an element.
/// - `SIGNED`: true if the index is a signed number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_indexed_address<const SHIFT: u32, const SIGNED: bool>(
    cpu: &mut Cpu<A>,
    op: Rxy,
) -> Result<(), Trap> {
    let index = match op.a2.index.index() {
        0 => 0,
        _ => cpu.register::<u32>(op.a2.index),
    };
    let index = index.wrapping_add(op.a2.displacement as u32);
    let index = if SIGNED { i64::from(index as i32) as u64 } else { index.into() };
    let base = match op.a2.base.index() {
        0 => 0,
        _ => cpu.register::<u64>(op.a2.base),
    };
    cpu.set_register(op.r1, cpu.wrap((index << SHIFT).wrapping_add(base)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_and_deposit_are_opposites() {
        let (value, mask) = (0x0123_4567_89AB_CDEF, 0xF0F0_0000_0000_000F);
        assert_eq!(extract_bits(value, mask), 0x02F0_0000_0000_0000);
        assert_eq!(deposit_bits(0x02F0_0000_0000_0000, mask), value & mask);
        assert_eq!((extract_bits(value, u64::MAX), deposit_bits(value, u64::MAX)), (value, value));
        assert_eq!((extract_bits(value, 0), deposit_bits(value, 0)), (0, 0));
    }
}
