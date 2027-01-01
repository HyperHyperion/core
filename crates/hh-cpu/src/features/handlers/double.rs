// SPDX-License-Identifier: QPL-1.0
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general2.c, esame.c and general3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that multiply and divide with a pair of registers. The even register
//! contains the high part of a number with double length, or the remainder.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, RrfA, SecondOperand};
use crate::operand::{Extend, Word};
use crate::program::{ProgramCode, Trap};

/// Writes a number with double length to a pair of registers.
///
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `pair`: the even register.
/// - `value`: the number.
#[inline(always)]
fn set_double<A: Arch, W: Word>(cpu: &mut Cpu<A>, pair: Register, value: u128) {
    cpu.set_register(pair, W::from_bits((value >> W::BITS) as u64));
    cpu.set_register(pair.next(), W::from_bits(value as u64));
}

/// Multiplies signed numbers. The product has double length.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
fn signed_product<W: Word>(a: W, b: W) -> u128 {
    (i128::from(a.to_signed()) * i128::from(b.to_signed())) as u128
}

/// `M`, `MR`, `MFY`: multiplies signed numbers of 32 bits.
///
/// - `F`: the instruction format.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The odd register of the pair contains the first number.
pub fn multiply<A: Arch, F: SecondOperand>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    multiply_double::<A, F, u32>(cpu, op, signed_product)
}

/// `MG`: multiplies signed numbers of 64 bits.
///
/// - `F`: the instruction format.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The odd register of the pair contains the first number.
pub fn multiply_long<A: Arch, F: SecondOperand>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    multiply_double::<A, F, u64>(cpu, op, signed_product)
}

/// `ML`, `MLR`, `MLG`, `MLGR`: multiplies unsigned numbers.
///
/// - `F`: the instruction format.
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The odd register of the pair contains the first number.
pub fn multiply_logical<A: Arch, F: SecondOperand, W: Word>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    multiply_double::<A, F, W>(cpu, op, |a, b| u128::from(a.to_bits()) * u128::from(b.to_bits()))
}

/// Multiplies the odd register of a pair by the second operand.
///
/// - `F`: the instruction format.
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `product`: multiplies two numbers. The result has double length.
#[inline(always)]
fn multiply_double<A: Arch, F: SecondOperand, W: Word>(
    cpu: &mut Cpu<A>,
    op: F,
    product: impl Fn(W, W) -> u128,
) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let second = op.second(cpu)?;
    set_double::<A, W>(cpu, pair, product(cpu.register(pair.next()), second));
    Ok(())
}

/// `MGRK`: multiplies the signed numbers in two registers. The product goes to a pair
/// of registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_registers<A: Arch>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let product = signed_product::<u64>(cpu.register(op.r2), cpu.register(op.r3));
    set_double::<A, u64>(cpu, op.r1, product);
    Ok(())
}

/// Writes the results of a division to a pair of registers.
///
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `pair`: the even register.
/// - `results`: the remainder and the quotient. `None` causes an exception.
#[inline(always)]
fn complete_division<A: Arch, W: Word>(
    cpu: &mut Cpu<A>,
    pair: Register,
    results: Option<(W, W)>,
) -> Result<(), Trap> {
    let (remainder, quotient) = results.ok_or(ProgramCode::FIXED_POINT_DIVIDE)?;
    cpu.set_register(pair, remainder);
    cpu.set_register(pair.next(), quotient);
    Ok(())
}

/// `D`, `DR`: divides a signed 64-bit number in a pair of registers by a 32-bit
/// number.
///
/// - `F`: the instruction format.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn divide<A: Arch, F: SecondOperand>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let divisor = i64::from(op.second::<A, i32>(cpu)?);
    let dividend = cpu.pair(pair) as i64;
    let quotient = dividend.checked_div(divisor).and_then(|exact| i32::try_from(exact).ok());
    let results = quotient.map(|quotient| ((dividend % divisor) as u32, quotient as u32));
    complete_division(cpu, pair, results)
}

/// `DSG`, `DSGF` and others: divides the signed 64-bit number in the odd register of a
/// pair.
///
/// - `F`: the instruction format.
/// - `M`: the type of the divisor.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn divide_single<A: Arch, F: SecondOperand, M: Extend<u64>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let divisor = op.second::<A, M>(cpu)?.extend() as i64;
    let dividend: i64 = cpu.register(pair.next());
    // The result is `None` if the divisor is zero, or if the quotient does not fit.
    let quotient = dividend.checked_div(divisor);
    let results = quotient.map(|quotient| ((dividend % divisor) as u64, quotient as u64));
    complete_division(cpu, pair, results)
}

/// `DL`, `DLR`, `DLG`, `DLGR`: divides an unsigned number with double length.
///
/// - `F`: the instruction format.
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn divide_logical<A: Arch, F: SecondOperand, W: Word>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let divisor = op.second::<A, W>(cpu)?.to_bits();
    let high = cpu.register::<W>(pair).to_bits();
    let low = cpu.register::<W>(pair.next()).to_bits();
    let results = if high == 0 && divisor != 0 {
        // Usually the high part is zero. A short division is then faster.
        Some((low % divisor, low / divisor))
    } else {
        // The quotient fits only if the high part is less than the divisor.
        let dividend = u128::from(high) << W::BITS | u128::from(low);
        let divisor_wide = u128::from(divisor);
        (high < divisor)
            .then(|| ((dividend % divisor_wide) as u64, (dividend / divisor_wide) as u64))
    };
    let results = results.map(|(rest, quotient)| (W::from_bits(rest), W::from_bits(quotient)));
    complete_division(cpu, pair, results)
}
