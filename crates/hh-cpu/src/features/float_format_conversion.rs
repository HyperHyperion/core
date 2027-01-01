// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that convert between hexadecimal and binary numbers.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::float::binary::{BinaryFloat, Kind, Number};
use crate::float::hexadecimal::{self, HexFloat};
use crate::float::{FloatControl, FloatException, FloatSize, Rounding, read_checked};
use crate::format::{Rre, RrfC};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::Trap;

/// The number of bits in the fraction of a long hexadecimal number.
const FRACTION_BITS: u32 = 56;

/// The instructions that change the format of a number.
#[derive(Clone, Copy, Debug)]
pub struct FloatFormatConversion;

impl<A: Arch> Feature<A> for FloatFormatConversion {
    fn name(&self) -> &'static str {
        "float-format-conversion"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["float-support"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB350), "TBEDR", into_binary::<A, u32>);
        set.add(Two(0xB351), "TBDR", into_binary::<A, u64>);
        set.add(Two(0xB358), "THDER", into_hexadecimal::<A, u32>);
        set.add(Two(0xB359), "THDR", into_hexadecimal::<A, u64>);
    }
}

/// `THDER`, `THDR`: converts a binary number to a long hexadecimal number.
///
/// The condition code is 3 if the number is too large, or if it is not a number. Then the
/// result is the largest number. If the number is too small, the result is zero, but the
/// condition code is 1 or 2.
///
/// - `S`: the size of the binary number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn into_hexadecimal<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    u64::require(cpu, op.r1)?;
    let number = read_checked::<A, S>(cpu, op.r2)?.unpack();
    // A hexadecimal fraction is less than one, and its exponent is a multiple of four. Thus
    // the exponent increases by one to four, and the fraction moves to the right.
    let exponent = (number.exponent >> 2) + 1;
    let zeros = (4 * exponent - 1 - number.exponent) as u32;
    let largest = (1 << FRACTION_BITS) - 1;
    let (exponent, fraction, condition) = match number.kind {
        Kind::Zero => (-hexadecimal::EXCESS, 0, 0),
        Kind::Finite if exponent < -hexadecimal::EXCESS => {
            (-hexadecimal::EXCESS, 0, number.condition())
        }
        Kind::Finite if exponent < hexadecimal::EXCESS => {
            let fraction = (number.significand >> (128 - FRACTION_BITS + zeros)) as u64;
            (exponent, fraction, number.condition())
        }
        _ => (hexadecimal::EXCESS - 1, largest, 3),
    };
    let result = hexadecimal::Number {
        negative: number.negative && !number.is_nan(),
        characteristic: exponent + hexadecimal::EXCESS,
        fraction,
    };
    <u64 as HexFloat>::pack(result).write(cpu, op.r1);
    cpu.psw.condition = condition;
    Ok(())
}

/// `TBEDR`, `TBDR`: converts a long hexadecimal number to a binary number. The condition code
/// is 3 if the number is too large. There are no IEEE exceptions.
///
/// - `S`: the size of the binary number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m3` is the rounding method.
fn into_binary<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: RrfC) -> Result<(), Trap> {
    S::require(cpu, op.r1)?;
    let source = HexFloat::unpack(read_checked::<A, u64>(cpu, op.r2)?);
    let rounding = Rounding::of_hexadecimal(op.m3.number())?;
    let number = Number::finite(
        source.negative,
        4 * (source.characteristic - hexadecimal::EXCESS) - 1,
        u128::from(source.fraction) << (128 - FRACTION_BITS),
    );
    let mut flags = FloatControl::default();
    let result = number.round::<S>(&mut flags, rounding.into(), 0)?;
    S::pack(result.number).write(cpu, op.r1);
    cpu.psw.condition =
        if flags.has_flag(FloatException::Overflow) { 3 } else { number.condition() };
    Ok(())
}
