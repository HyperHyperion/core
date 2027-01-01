// SPDX-License-Identifier: QPL-1.0
// DECIMAL.C    (C) Copyright Roger Bowler, 1991-2012
//              (C) and others 2013-2022
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from decimal.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The decimal instructions.

use crate::access::{Access, Blocks, Span};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Ss, Ss2};
use crate::instruction_set::Opcode::One;
use crate::instruction_set::{Handler, Installer};
use crate::operation::compare_logical;
use crate::packed::{MAXIMUM_LENGTH, MINUS_SIGNS, Packed};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;

/// The decimal instructions.
#[derive(Clone, Copy, Debug)]
pub struct Decimal;

impl<A: Arch> Feature<A> for Decimal {
    fn name(&self) -> &'static str {
        "decimal"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xFA), "AP", change_decimal(|first, second| first + second));
        set.add(One(0xFB), "SP", change_decimal(|first, second| first - second));
        set.add(One(0xF8), "ZAP", zero_and_add);
        set.add(One(0xF9), "CP", compare_decimal);
        set.add(One(0xFC), "MP", multiply_decimal);
        set.add(One(0xFD), "DP", divide_decimal);
        set.add(One(0xF0), "SRP", shift_and_round_decimal);
        set.add(One(0xDE), "ED", edit::<A, false>);
        set.add(One(0xDF), "EDMK", edit::<A, true>);
    }
}

/// The maximum number of bytes in the second operand of `MP` and `DP`.
const MAXIMUM_FACTOR: u64 = 8;

/// Reads a packed decimal number after the CPU examined access to it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `span`: the absolute addresses of the number.
/// - `length`: the number of bytes.
fn read<A: Arch>(cpu: &Cpu<A>, span: Span, length: u64) -> Result<Packed, Trap> {
    Packed::from_bits(cpu.read_integer(span, length)?)
}

/// Writes a packed decimal number after the CPU examined access to its place.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `span`: the absolute addresses of the place.
/// - `length`: the number of bytes.
/// - `number`: the number. It loses digits on the left if they do not fit.
fn write<A: Arch>(cpu: &Cpu<A>, span: Span, length: u64, number: Packed) -> Result<(), Trap> {
    let mut buffer = [0; MAXIMUM_LENGTH];
    let bytes = &mut buffer[..length as usize];
    number.write(bytes);
    cpu.write_span(span, bytes)
}

/// Examines access to two operands, and then reads the two numbers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `access`: the type of access to the first operand.
/// - returns: the place of the first operand, and the two numbers.
fn read_operands<A: Arch>(
    cpu: &mut Cpu<A>,
    op: &Ss2,
    access: Access,
) -> Result<(Span, Packed, Packed), Trap> {
    let first = cpu.span(cpu.operand(op.a1), op.length1, access)?;
    let second = cpu.span(cpu.operand(op.a2), op.length2, Access::Fetch)?;
    Ok((first, read(cpu, first, op.length1)?, read(cpu, second, op.length2)?))
}

/// Writes the result of an operation that can have an overflow, and sets the condition
/// code. An overflow causes an interruption if the program mask permits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `span`: the absolute addresses of the first operand.
/// - `length`: the number of bytes in the first operand.
/// - `result`: the result. It loses digits on the left if they do not fit.
/// - `overflow`: true if the result does not have all digits.
fn complete<A: Arch>(
    cpu: &mut Cpu<A>,
    span: Span,
    length: u64,
    result: Packed,
    overflow: bool,
) -> Result<(), Trap> {
    // A zero receives the plus sign, but not if the other digits did not fit.
    let result = if overflow { result } else { result.with_positive_zero() };
    write(cpu, span, length, result)?;
    if !overflow {
        cpu.psw.condition = compare_logical(result, Packed::from(0));
        return Ok(());
    }
    cpu.psw.condition = 3;
    if cpu.psw.program_mask & Psw::DECIMAL_OVERFLOW != 0 {
        return Err(ProgramCode::DECIMAL_OVERFLOW.into());
    }
    Ok(())
}

/// Returns the number of digits in a packed decimal number.
///
/// - `length`: the number of bytes.
fn capacity(length: u64) -> u32 {
    2 * length as u32 - 1
}

/// Makes a handler for `AP` or `SP`.
///
/// - `operation`: calculates the result from the two numbers.
fn change_decimal<A: Arch>(
    operation: impl Fn(Packed, Packed) -> Packed + Copy + 'static,
) -> impl Handler<A, Ss2> {
    move |cpu: &mut Cpu<A>, op: Ss2| {
        let (span, first, second) = read_operands(cpu, &op, Access::Store)?;
        let result = operation(first, second);
        complete(cpu, span, op.length1, result, result.digit_count() > capacity(op.length1))
    }
}

/// `ZAP`: copies a number, and changes its length. The first operand can contain any
/// data before the instruction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn zero_and_add<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let from = cpu.span(cpu.operand(op.a2), op.length2, Access::Fetch)?;
    let to = cpu.span(cpu.operand(op.a1), op.length1, Access::Store)?;
    let number = read(cpu, from, op.length2)?;
    complete(cpu, to, op.length1, number, number.digit_count() > capacity(op.length1))
}

/// `CP`: compares two numbers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn compare_decimal<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let (_, first, second) = read_operands(cpu, &op, Access::Fetch)?;
    cpu.psw.condition = compare_logical(first, second);
    Ok(())
}

/// Examines the lengths of the operands of `MP` and `DP`.
///
/// - `op`: the operands.
fn require_short_factor(op: &Ss2) -> Result<(), Trap> {
    if op.length2 > MAXIMUM_FACTOR || op.length2 >= op.length1 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    Ok(())
}

/// `MP`: multiplies two numbers. The first operand must have a byte of zeros on its left
/// for each byte of the second operand. Thus the product always fits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn multiply_decimal<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    require_short_factor(&op)?;
    let (span, first, second) = read_operands(cpu, &op, Access::Store)?;
    if first.digit_count() > capacity(op.length1 - op.length2) {
        return Err(ProgramCode::DATA.into());
    }
    write(cpu, span, op.length1, first * second)
}

/// `DP`: divides two numbers. The quotient replaces the left part of the first operand.
/// The remainder replaces the right part, and has the length of the second operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn divide_decimal<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    require_short_factor(&op)?;
    let (span, dividend, divisor) = read_operands(cpu, &op, Access::Store)?;
    if divisor.is_zero() {
        return Err(ProgramCode::DECIMAL_DIVIDE.into());
    }
    let (quotient, remainder) = (dividend / divisor, dividend % divisor);
    let quotient_length = op.length1 - op.length2;
    if quotient.digit_count() > capacity(quotient_length) {
        return Err(ProgramCode::DECIMAL_DIVIDE.into());
    }
    let mut buffer = [0; MAXIMUM_LENGTH];
    let bytes = &mut buffer[..op.length1 as usize];
    let (left, right) = bytes.split_at_mut(quotient_length as usize);
    quotient.write(left);
    remainder.write(right);
    cpu.write_span(span, bytes)
}

/// `SRP`: moves the digits of a number to the left, or to the right with rounding.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low six bits of the second address are a signed number. It
///   is the number of digits to shift to the left. The second length is the rounding
///   digit plus one.
fn shift_and_round_decimal<A: Arch>(cpu: &mut Cpu<A>, op: Ss2) -> Result<(), Trap> {
    let shift = cpu.address(op.a2) as u32 & 0x3F;
    let rounding = op.length2 as u8 - 1;
    let span = cpu.span(cpu.operand(op.a1), op.length1, Access::Store)?;
    let number = read(cpu, span, op.length1)?;
    if rounding > 9 {
        return Err(ProgramCode::DATA.into());
    }
    let (result, overflow) = if shift < 32 {
        let has_lost_digits = number.digit_count() + shift > capacity(op.length1);
        (number.shift_left(shift), has_lost_digits && !number.is_zero())
    } else {
        (number.shift_right(64 - shift, rounding), false)
    };
    complete(cpu, span, op.length1, result, overflow)
}

/// The pattern byte that `ED` replaces by a digit, or by the fill byte if all digits
/// before it are zero.
const DIGIT_SELECTOR: u8 = 0x20;
/// A digit selector that causes `ED` to write all digits after it.
const SIGNIFICANCE_STARTER: u8 = 0x21;
/// The pattern byte that is between two numbers.
const FIELD_SEPARATOR: u8 = 0x22;
/// The high half byte of a digit in the result.
const ZONE: u8 = 0xF0;

/// `ED`, `EDMK`: changes a packed decimal number into text. The first operand contains a
/// pattern, and the result replaces it.
///
/// - `MARK`: true to write the address of the first digit that is not zero to register 1.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The length is that of the pattern.
fn edit<A: Arch, const MARK: bool>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let (to, from) = (cpu.operand(op.a1), cpu.operand(op.a2));
    let target = cpu.span(to, op.length, Access::Store)?;
    let mut buffer = [0; 256];
    let pattern = &mut buffer[..op.length as usize];
    cpu.read_span(target, pattern)?;

    // The instruction must not use a source byte that it does not need. Thus examine
    // access to one byte at a time.
    let mut source = Blocks::<2>::new(Access::Fetch, from.space);
    let mut position = from;
    let fill = pattern[0];
    // The second digit of a source byte, after the instruction used the first digit.
    let mut second_digit = None;
    let (mut is_significant, mut has_digits, mut mark) = (false, false, None);
    for (offset, byte) in (0..).zip(&mut *pattern) {
        let selector = *byte;
        if !matches!(selector, DIGIT_SELECTOR | SIGNIFICANCE_STARTER) {
            if selector == FIELD_SEPARATOR {
                (is_significant, has_digits) = (false, false);
            }
            if !is_significant {
                *byte = fill;
            }
            continue;
        }

        let mut is_end_of_plus_number = false;
        let digit = if let Some(digit) = second_digit.take() {
            digit
        } else {
            let absolute = source.absolute(cpu, position.address)?;
            let digits: u8 = cpu.storage().load(absolute)?;
            position = cpu.after(position, 1);
            match digits & 0x0F {
                digit @ 0..=9 => second_digit = Some(digit),
                sign => is_end_of_plus_number = !MINUS_SIGNS.contains(&sign),
            }
            digits >> 4
        };
        if digit > 9 {
            return Err(ProgramCode::DATA.into());
        }
        if digit != 0 {
            if !is_significant {
                mark = Some(offset);
            }
            (is_significant, has_digits) = (true, true);
        }
        *byte = if is_significant { ZONE | digit } else { fill };
        is_significant |= selector == SIGNIFICANCE_STARTER;
        is_significant &= !is_end_of_plus_number;
    }
    cpu.write_span(target, pattern)?;
    if let Some(offset) = mark.filter(|_| MARK) {
        cpu.insert_address(Register::new(1), cpu.after(to, offset).address, false);
    }
    cpu.psw.condition = match (has_digits, is_significant) {
        (false, _) => 0,
        (true, true) => 1,
        (true, false) => 2,
    };
    Ok(())
}
