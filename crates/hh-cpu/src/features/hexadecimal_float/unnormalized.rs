// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that multiply two long numbers, and do not normalize the extended product.
//!
//! A program can thus calculate with fractions that are longer than an extended number. The
//! characteristic does not cause an exception.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::hexadecimal::{HexFloat, Number};
use crate::float::{FloatSize, ThreeFloatOperands, read_checked};
use crate::format::Register;
use crate::program::Trap;

/// The part of an extended result that an instruction writes.
pub trait Part: 'static {
    /// Examines that the program is permitted to use the register for the product.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register of the first operand.
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap>;

    /// Writes the part.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register of the first operand.
    /// - `high`, `low`: the two long numbers of the extended result.
    fn write<A: Arch>(cpu: &mut Cpu<A>, register: Register, high: u64, low: u64);
}

/// The instruction writes the high part to one register.
pub struct High;
/// The instruction writes the low part to one register.
pub struct Low;
/// The instruction writes a pair of registers.
pub struct Both;

impl Part for High {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        u64::require(cpu, register)
    }

    #[inline(always)]
    fn write<A: Arch>(cpu: &mut Cpu<A>, register: Register, high: u64, _low: u64) {
        high.write(cpu, register);
    }
}

impl Part for Low {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        u64::require(cpu, register)
    }

    #[inline(always)]
    fn write<A: Arch>(cpu: &mut Cpu<A>, register: Register, _high: u64, low: u64) {
        low.write(cpu, register);
    }
}

impl Part for Both {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        u128::require(cpu, register)
    }

    #[inline(always)]
    fn write<A: Arch>(cpu: &mut Cpu<A>, register: Register, high: u64, low: u64) {
        // The register of the addend can be the second register of the pair.
        let first = Register::new(register.number() & 13);
        (u128::from(high) << 64 | u128::from(low)).write(cpu, first);
    }
}

/// Multiplies two long numbers. The product has all digits.
///
/// - `first`, `second`: the numbers.
fn product(first: u64, second: u64) -> Number<u128> {
    let (first, second) = (first.unpack(), second.unpack());
    Number {
        negative: first.negative != second.negative,
        characteristic: first.characteristic + second.characteristic - 64,
        fraction: u128::from(first.fraction) * u128::from(second.fraction),
    }
}

/// Writes a result.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register of the first operand.
/// - `number`: the result.
fn write<A: Arch, P: Part>(cpu: &mut Cpu<A>, register: Register, number: Number<u128>) {
    const DIGITS: u32 = u64::DIGITS;
    let high = Number {
        negative: number.negative,
        characteristic: number.characteristic,
        fraction: (number.fraction >> (DIGITS * 4)) as u64,
    };
    let low = Number {
        negative: number.negative,
        characteristic: number.characteristic - DIGITS as i32,
        fraction: number.fraction as u64 & ((1 << (DIGITS * 4)) - 1),
    };
    P::write(cpu, register, u64::pack(high), u64::pack(low));
}

/// `MYR`, `MY`, `MYHR`, `MYH`, `MYLR`, `MYL`: multiplies the second and the third operand.
///
/// - `P`: the part of the product that the instruction writes.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_unnormalized<A: Arch, F: ThreeFloatOperands, P: Part>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    P::require(cpu, op.first())?;
    let third = read_checked(cpu, op.third())?;
    let second = op.second(cpu)?;
    write::<A, P>(cpu, op.first(), product(second, third));
    Ok(())
}

/// Adds a long number to an extended product. The sum has the characteristic of the product.
/// The digits that do not fit are lost.
///
/// - `product`: the extended product.
/// - `addend`: the long number.
fn add_to_product(product: Number<u128>, addend: Number<u64>) -> Number<u128> {
    const MASK: u128 = (1 << (u128::DIGITS * 4)) - 1;
    let addend = addend.lengthen::<u128>();
    // Move the digits such that the characteristics are the same. Tell if digits are lost.
    let distance = (addend.characteristic - product.characteristic) * 4;
    let bits = distance.unsigned_abs();
    let (moved, lost_left, lost_right) = if distance >= 0 {
        let moved = addend.fraction.checked_shl(bits).unwrap_or(0) & MASK;
        (moved, moved.checked_shr(bits).unwrap_or(0) != addend.fraction, false)
    } else {
        let moved = addend.fraction.checked_shr(bits).unwrap_or(0);
        (moved, false, moved.checked_shl(bits).unwrap_or(0) != addend.fraction)
    };
    let (negative, fraction) = if product.negative == addend.negative {
        (product.negative, product.fraction + moved)
    } else if lost_left {
        // The addend is larger than each product.
        (addend.negative, moved.wrapping_sub(product.fraction))
    } else if product.fraction >= moved + u128::from(lost_right) {
        // The digits that were lost at the right make the difference smaller.
        (product.negative, product.fraction - moved - u128::from(lost_right))
    } else {
        (addend.negative, moved - product.fraction)
    };
    // Only a true zero always has the plus sign.
    let is_zero = fraction == 0 && !lost_left && !lost_right;
    Number { negative: negative && !is_zero, fraction: fraction & MASK, ..product }
}

/// `MAYR`, `MAY`, `MAYHR`, `MAYH`, `MAYLR`, `MAYL`: multiplies the second and the third operand,
/// and then adds the first operand, which is a long number.
///
/// - `P`: the part of the sum that the instruction writes.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. For [`Both`], the first operand can be each register of the pair.
pub fn multiply_add_unnormalized<A: Arch, F: ThreeFloatOperands, P: Part>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let addend: u64 = read_checked(cpu, op.first())?;
    let third = read_checked(cpu, op.third())?;
    let second = op.second(cpu)?;
    let sum = add_to_product(product(second, third), addend.unpack());
    write::<A, P>(cpu, op.first(), sum);
    Ok(())
}
