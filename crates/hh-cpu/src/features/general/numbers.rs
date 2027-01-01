// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT \& CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions for register pairs and for packed decimal formats.

use hh_storage::{Addressing, MainStorage};

use crate::access::{Access, Span};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::features::handlers::{convert_to_binary, convert_to_decimal};
use crate::format::{Rr, Rs, Rx, SecondOperand, Ss2};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;
use crate::operand::Word;
use crate::operation::{Outcome, sign_condition, signed};
use crate::program::{ProgramCode, Trap};

/// Adds the instructions of this module.
///
/// - `set`: the installer.
pub(super) fn install<A: Arch>(set: &mut Installer<A>) {
    set.add(One(0x1C), "MR", multiply::<A, Rr<false>>);
    set.add(One(0x5C), "M", multiply::<A, Rx<false>>);
    set.add(One(0x1D), "DR", divide::<A, Rr<false>>);
    set.add(One(0x5D), "D", divide::<A, Rx<false>>);
    set.add(One(0x8E), "SRDA", shift_right_double);
    set.add(One(0x8F), "SLDA", shift_left_double);
    set.add(One(0x4F), "CVB", convert_to_binary::<A, u32, false>);
    set.add(One(0x4E), "CVD", convert_to_decimal::<A, u32, false>);
    set.add(One(0xF1), "MVO", move_with_offset);
    set.add(One(0xF2), "PACK", pack);
    set.add(One(0xF3), "UNPK", unpack);
}

/// `M`, `MR`: multiplies signed numbers. The product has 64 bits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The odd register of the pair contains the first number.
fn multiply<A: Arch, F: SecondOperand>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let second: i32 = op.second(cpu)?;
    let product = i64::from(cpu.register::<i32>(pair.next())) * i64::from(second);
    cpu.set_pair(pair, product as u64);
    Ok(())
}

/// `D`, `DR`: divides a 64-bit number by a 32-bit number. The remainder goes to
/// the even register, and the quotient to the odd register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn divide<A: Arch, F: SecondOperand>(cpu: &mut Cpu<A>, op: F) -> Result<(), Trap> {
    let pair = op.first();
    cpu.require_even(pair)?;
    let divisor = i64::from(op.second::<A, i32>(cpu)?);
    let dividend = cpu.pair(pair) as i64;
    let quotient = dividend.checked_div(divisor).and_then(|exact| i32::try_from(exact).ok());
    let quotient = quotient.ok_or(ProgramCode::FIXED_POINT_DIVIDE)?;
    cpu.set_register(pair, (dividend % divisor) as u32);
    cpu.set_register(pair.next(), quotient as u32);
    Ok(())
}

/// `SRDA`: shifts a signed 64-bit number to the right.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn shift_right_double<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let value = cpu.pair(op.r1) as i64 >> super::shift_count(cpu, op);
    cpu.set_pair(op.r1, value as u64);
    cpu.psw.condition = sign_condition(value as u64);
    Ok(())
}

/// `SLDA`: shifts a signed 64-bit number to the left. The sign does not change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn shift_left_double<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let outcome = shift_left_signed(cpu.pair(op.r1), super::shift_count(cpu, op));
    cpu.set_pair(op.r1, outcome.value);
    cpu.complete(outcome)
}

/// Shifts a signed number to the left. The sign does not change.
///
/// - `value`: the number.
/// - `count`: the number of bits, less than 64.
pub(super) fn shift_left_signed<W: Word>(value: W, count: u32) -> Outcome<W> {
    // The number has 64 bits or less. Thus 128 bits hold the exact result.
    let exact = i128::from(value.to_signed()) << count;
    let shifted = W::from_register(exact as u64);
    let result = shifted.and(W::SIGN.not()).or(value.and(W::SIGN));
    signed(result, i128::from(result.to_signed()) != exact)
}

/// Reads an operand from right to left. After the operand, it continues with
/// zeros.
struct RightToLeft {
    span: Span,
    /// The number of bytes that it did not read.
    remaining: u64,
}

impl RightToLeft {
    /// Returns the next byte.
    ///
    /// - `storage`: main storage.
    fn next(&mut self, storage: &MainStorage) -> Result<u8, Addressing> {
        if self.remaining == 0 {
            return Ok(0);
        }
        self.remaining -= 1;
        storage.load(self.span.at(self.remaining))
    }
}

/// Starts an instruction that reads the second operand and writes the first
/// operand from right to left. It returns both operands.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn open<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(Span, RightToLeft), Trap> {
    let span = cpu.span(cpu.address(op.a2), op.length2, Access::Fetch)?;
    let target = cpu.span(cpu.address(op.a1), op.length1, Access::Store)?;
    Ok((target, RightToLeft { span, remaining: op.length2 }))
}

/// `MVO`: moves a number half a byte to the left. The right half of the last
/// byte, which usually contains a sign, does not change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn move_with_offset<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let (target, mut source) = open(cpu, op)?;
    let storage = cpu.storage();
    let mut low = storage.load::<u8>(target.at(op.length1 - 1))? & 0x0F;
    for offset in (0..op.length1).rev() {
        let byte = source.next(storage)?;
        storage.store(target.at(offset), byte << 4 | low)?;
        low = byte >> 4;
    }
    Ok(())
}

/// `PACK`: changes a zoned decimal number into a packed decimal number. The
/// instruction does not examine the digits and the sign.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn pack<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let (target, mut source) = open(cpu, op)?;
    let storage = cpu.storage();
    // The sign is on the left in the last zoned byte, and on the right in the
    // last packed byte.
    let last = source.next(storage)?.rotate_left(4);
    storage.store(target.at(op.length1 - 1), last)?;
    for offset in (0..op.length1 - 1).rev() {
        let low = source.next(storage)? & 0x0F;
        let high = source.next(storage)? << 4;
        storage.store(target.at(offset), high | low)?;
    }
    Ok(())
}

/// `UNPK`: changes a packed decimal number into a zoned decimal number. The
/// instruction does not examine the digits and the sign.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn unpack<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let (target, mut source) = open(cpu, op)?;
    let storage = cpu.storage();
    let last = source.next(storage)?.rotate_left(4);
    storage.store(target.at(op.length1 - 1), last)?;
    // Each packed byte gives two zoned bytes. This is the digit for the second.
    let mut high = None;
    for offset in (0..op.length1 - 1).rev() {
        let digit = match high.take() {
            Some(digit) => digit,
            None => {
                let byte = source.next(storage)?;
                high = Some(byte >> 4);
                byte & 0x0F
            }
        };
        storage.store(target.at(offset), 0xF0 | digit)?;
    }
    Ok(())
}
