// SPDX-License-Identifier: QPL-1.0
// INLINE.H     (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2022
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from inline.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Arithmetic and logical operations, and the handlers that use them.
//!
//! Many instructions differ only in the operation, the register size, and the
//! place of the second operand. Thus this module divides them into two parts:
//!
//! - An operation, such as [`add`], is a function of two numbers. It does not
//!   know about registers, storage or the PSW.
//! - A handler maker, such as [`calculate`], returns a handler that reads the
//!   operands, calls an operation, and writes the result.
//!
//! For example, `calculate::<A, Rx, u32, i16>(add)` is `ADD HALFWORD`.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::SecondOperand;
use crate::instruction_set::Handler;
use crate::operand::{Extend, Word};
use crate::program::Trap;

/// The result of an operation that sets the condition code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome<W> {
    /// The result.
    pub value: W,
    /// The condition code, 0 to 3.
    pub condition: u8,
    /// True if a signed result did not fit.
    pub overflow: bool,
}

/// Returns the condition code for a signed number: 0 for zero, 1 for less than
/// zero, 2 for more than zero.
///
/// - `value`: the number.
#[inline(always)]
pub fn sign_condition<W: Word>(value: W) -> u8 {
    if value == W::default() {
        0
    } else if value.is_negative() {
        1
    } else {
        2
    }
}

/// Makes the outcome of a signed operation.
///
/// - `value`: the result.
/// - `overflow`: true if the result did not fit.
#[inline(always)]
pub fn signed<W: Word>(value: W, overflow: bool) -> Outcome<W> {
    Outcome { value, condition: if overflow { 3 } else { sign_condition(value) }, overflow }
}

/// Makes the outcome of an unsigned addition or subtraction. Condition code bit 0
/// is the carry. Bit 1 is one if the result is not zero.
///
/// - `value`: the result.
/// - `carry`: the carry out of the high bit.
#[inline(always)]
fn logical<W: Word>(value: W, carry: bool) -> Outcome<W> {
    let condition = u8::from(carry) << 1 | u8::from(value != W::default());
    Outcome { value, condition, overflow: false }
}

/// Makes the outcome of a bit operation: condition code 1 if it is not zero.
///
/// - `value`: the result.
#[inline(always)]
fn bits<W: Word>(value: W) -> Outcome<W> {
    Outcome { value, condition: u8::from(value != W::default()), overflow: false }
}

/// Adds signed numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn add<W: Word>(a: W, b: W) -> Outcome<W> {
    let (value, _) = a.carrying_add(b);
    // An overflow gives a sign that is different from the sign of both operands.
    signed(value, a.xor(value).and(b.xor(value)).is_negative())
}

/// Subtracts signed numbers.
///
/// - `a`: the number to subtract from.
/// - `b`: the number to subtract.
#[inline(always)]
pub fn subtract<W: Word>(a: W, b: W) -> Outcome<W> {
    let Outcome { value, .. } = subtract_logical(a, b);
    signed(value, a.xor(b).and(a.xor(value)).is_negative())
}

/// Adds unsigned numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn add_logical<W: Word>(a: W, b: W) -> Outcome<W> {
    let (value, carry) = a.carrying_add(b);
    logical(value, carry)
}

/// Subtracts unsigned numbers. The condition code never is zero, because the
/// architecture sets the carry if there is no borrow.
///
/// - `a`: the number to subtract from.
/// - `b`: the number to subtract.
#[inline(always)]
pub fn subtract_logical<W: Word>(a: W, b: W) -> Outcome<W> {
    let value = a.carrying_add(b.not()).0.carrying_add(W::from_bits(1)).0;
    logical(value, a >= b)
}

/// Returns the bits that are one in both numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn and<W: Word>(a: W, b: W) -> Outcome<W> {
    bits(a.and(b))
}

/// Returns the bits that are one in one or both numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn or<W: Word>(a: W, b: W) -> Outcome<W> {
    bits(a.or(b))
}

/// Returns the bits that are different in the two numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn xor<W: Word>(a: W, b: W) -> Outcome<W> {
    bits(a.xor(b))
}

/// Adds unsigned numbers and a carry. To subtract, use the complement of the second
/// number: a carry then means that there is no borrow.
///
/// - `a`, `b`: the numbers.
/// - `carry`: true to add one more.
#[inline(always)]
pub fn add_with_carry<W: Word>(a: W, b: W, carry: bool) -> Outcome<W> {
    let (partial, first) = a.carrying_add(b);
    let (value, second) = partial.carrying_add(W::from_bits(carry.into()));
    logical(value, first | second)
}

/// Multiplies signed numbers.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn multiply<W: Word>(a: W, b: W) -> Outcome<W> {
    let value = a.multiply(b);
    let exact = i128::from(a.to_signed()) * i128::from(b.to_signed());
    signed(value, i128::from(value.to_signed()) != exact)
}

/// Shifts a signed number to the left. The sign does not change.
///
/// - `value`: the number.
/// - `count`: the number of bits, less than 64.
#[inline(always)]
pub fn shift_left<W: Word>(value: W, count: u32) -> Outcome<W> {
    // The number has 64 bits or less. Thus 128 bits hold the exact result.
    let exact = i128::from(value.to_signed()) << count;
    let shifted = W::from_bits(exact as u64);
    let result = shifted.and(W::SIGN.not()).or(value.and(W::SIGN));
    signed(result, i128::from(result.to_signed()) != exact)
}

/// Shifts a signed number to the right.
///
/// - `value`: the number.
/// - `count`: the number of bits, less than 64.
#[inline(always)]
pub fn shift_right<W: Word>(value: W, count: u32) -> Outcome<W> {
    signed(W::from_bits((value.to_signed() >> count) as u64), false)
}

/// Returns the second number, and sets the condition code for its sign.
///
/// - `_a`: the number that the instruction replaces.
/// - `b`: the number to load.
#[inline(always)]
pub fn load_and_test<W: Word>(_a: W, b: W) -> Outcome<W> {
    signed(b, false)
}

/// Returns the second number with the opposite sign.
///
/// - `_a`: the number that the instruction replaces.
/// - `b`: the number.
#[inline(always)]
pub fn load_complement<W: Word>(_a: W, b: W) -> Outcome<W> {
    subtract(W::default(), b)
}

/// Returns the second number without its sign.
///
/// - `a`: the number that the instruction replaces.
/// - `b`: the number.
#[inline(always)]
pub fn load_positive<W: Word>(a: W, b: W) -> Outcome<W> {
    if b.is_negative() { load_complement(a, b) } else { load_and_test(a, b) }
}

/// Returns the negative number with the same magnitude. Zero stays zero.
///
/// - `a`: the number that the instruction replaces.
/// - `b`: the number.
#[inline(always)]
pub fn load_negative<W: Word>(a: W, b: W) -> Outcome<W> {
    if b.is_negative() { load_and_test(a, b) } else { load_complement(a, b) }
}

/// Returns the condition code for two unsigned numbers.
///
/// - `a`: the first operand.
/// - `b`: the second operand.
#[inline(always)]
pub fn compare_logical<W: Ord>(a: W, b: W) -> u8 {
    match a.cmp(&b) {
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Greater => 2,
    }
}

/// Returns the condition code for two signed numbers.
///
/// - `a`: the first operand.
/// - `b`: the second operand.
#[inline(always)]
pub fn compare<W: Word>(a: W, b: W) -> u8 {
    // The opposite sign bit changes the signed order into the unsigned order.
    compare_logical(a.xor(W::SIGN), b.xor(W::SIGN))
}

/// Makes a handler that replaces the first operand and sets the condition code.
/// A signed overflow causes a program interruption if the program mask permits.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
/// - `operation`: calculates the result from the two operands.
pub fn calculate<A: Arch, F: SecondOperand, W: Word, M: Extend<W>>(
    operation: impl Fn(W, W) -> Outcome<W> + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let second = op.second::<A, M>(cpu)?.extend();
        let outcome = operation(cpu.register(op.first()), second);
        cpu.set_register(op.target(), outcome.value);
        cpu.complete(outcome)
    }
}

/// `ALC`, `SLB` and others: adds or subtracts unsigned numbers with the carry of the
/// instruction before, which is in the condition code.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `SUBTRACT`: true to subtract the second operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn calculate_with_carry<A: Arch, F: SecondOperand, W: Word, const SUBTRACT: bool>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let second: W = op.second(cpu)?;
    let second = if SUBTRACT { second.not() } else { second };
    let carry = cpu.psw.condition & 2 != 0;
    let outcome = add_with_carry(cpu.register(op.first()), second, carry);
    cpu.set_register(op.target(), outcome.value);
    cpu.complete(outcome)
}

/// Makes a handler that replaces the first operand and does not change the
/// condition code.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
/// - `operation`: calculates the result from the two operands.
pub fn replace<A: Arch, F: SecondOperand, W: Word, M: Extend<W>>(
    operation: impl Fn(W, W) -> W + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let second = op.second::<A, M>(cpu)?.extend();
        let value = operation(cpu.register(op.first()), second);
        cpu.set_register(op.target(), value);
        Ok(())
    }
}

/// Makes a handler that loads the second operand.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
pub fn load<A: Arch, F: SecondOperand, W: Word, M: Extend<W>>() -> impl Handler<A, F> {
    replace::<A, F, W, M>(|_, second| second)
}

/// Makes a handler that only sets the condition code.
///
/// - `F`: the instruction format.
/// - `W`: the part of the register that the instruction uses.
/// - `M`: the type of the second operand.
/// - `operation`: calculates the condition code from the two operands.
pub fn test<A: Arch, F: SecondOperand, W: Word, M: Extend<W>>(
    operation: impl Fn(W, W) -> u8 + Copy + 'static,
) -> impl Handler<A, F> {
    move |cpu: &mut Cpu<A>, op: F| {
        let second = op.second::<A, M>(cpu)?.extend();
        cpu.psw.condition = operation(cpu.register(op.first()), second);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers near each limit of a 32-bit register.
    const NUMBERS: [u32; 9] =
        [0, 1, 2, 0x7FFF_FFFE, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, 0xFFFF_FFFE, 0xFFFF_FFFF];

    /// Checks an outcome against the exact result.
    fn check_signed(outcome: Outcome<u32>, exact: i64) {
        assert_eq!(outcome.value, exact as u32);
        assert_eq!(outcome.overflow, i32::try_from(exact).is_err());
        let condition = if outcome.overflow { 3 } else { [1, 0, 2][(exact.signum() + 1) as usize] };
        assert_eq!(outcome.condition, condition, "{exact}");
    }

    #[test]
    fn arithmetic_agrees_with_wide_integers() {
        for a in NUMBERS {
            check_signed(load_complement(0, a), -i64::from(a as i32));
            check_signed(load_positive(0, a), i64::from(a as i32).abs());
            check_signed(load_negative(0, a), -i64::from(a as i32).abs());
            for b in NUMBERS {
                let (signed_a, signed_b) = (i64::from(a as i32), i64::from(b as i32));
                check_signed(add(a, b), signed_a + signed_b);
                check_signed(subtract(a, b), signed_a - signed_b);

                let exact = u64::from(a) + u64::from(b);
                let outcome = add_logical(a, b);
                assert_eq!(outcome.value, exact as u32);
                assert_eq!(outcome.condition >> 1 == 1, exact > u32::MAX.into());
                assert_eq!(outcome.condition & 1 == 1, exact as u32 != 0);

                let outcome = subtract_logical(a, b);
                assert_eq!(outcome.value, a.wrapping_sub(b));
                assert_eq!(outcome.condition, if a < b { 1 } else { 2 + u8::from(a != b) });

                assert_eq!(compare(a, b), compare_logical(signed_a, signed_b));
            }
        }
    }
}
