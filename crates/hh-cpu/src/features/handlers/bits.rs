// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from general3.c and esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that shift, rotate and select bits.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{RieF, Rsy};
use crate::instruction_set::Handler;
use crate::operand::Word;
use crate::operation::{Outcome, sign_condition};
use crate::program::Trap;

/// Returns the shift count: the low six bits of the operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn shift_count<A: Arch>(cpu: &Cpu<A>, op: Rsy) -> u32 {
    cpu.address(op.a2) as u32 & 63
}

/// Makes a handler that shifts the third operand and does not change the condition
/// code: `SLLG`, `SRLK` and others.
///
/// - `W`: the part of each register that the instruction uses.
/// - `operation`: shifts a number. The number has zeros on the left, and the handler
///   uses only the low bits of the result.
pub fn shift<A: Arch, W: Word>(
    operation: impl Fn(u64, u32) -> u64 + Copy + 'static,
) -> impl Handler<A, Rsy> {
    move |cpu: &mut Cpu<A>, op: Rsy| {
        let shifted = operation(cpu.register::<W>(op.r3).to_bits(), shift_count(cpu, op));
        cpu.set_register(op.r1, W::from_bits(shifted));
        Ok(())
    }
}

/// Makes a handler that shifts the third operand as a signed number: `SLAG`, `SRAK`
/// and others.
///
/// - `W`: the part of each register that the instruction uses.
/// - `operation`: shifts a number.
pub fn shift_signed<A: Arch, W: Word>(
    operation: impl Fn(W, u32) -> Outcome<W> + Copy + 'static,
) -> impl Handler<A, Rsy> {
    move |cpu: &mut Cpu<A>, op: Rsy| {
        let outcome = operation(cpu.register(op.r3), shift_count(cpu, op));
        cpu.set_register(op.r1, outcome.value);
        cpu.complete(outcome)
    }
}

/// `RLL`, `RLLG`: rotates the third operand to the left.
///
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn rotate<A: Arch, W: Word>(cpu: &mut Cpu<A>, op: Rsy) -> Result<(), Trap> {
    let bits = cpu.register::<W>(op.r3).to_bits();
    let count = shift_count(cpu, op) % W::BITS;
    // For a count of zero, the second part is the number. Thus it changes nothing.
    let rotated = bits << count | bits >> ((W::BITS - count) % W::BITS);
    cpu.set_register(op.r1, W::from_bits(rotated));
    Ok(())
}

/// Returns a number in which the selected bits are one. Bit 0 is the high bit. If the
/// first bit is after the last bit, the selection continues from the last bit of the
/// number to bit 0.
///
/// - `first`, `last`: the limits of the selection. The function uses only the bits
///   that a bit number of `W` has.
fn selection<W: Word>(first: u8, last: u8) -> W {
    let highest = W::BITS - 1;
    let all = W::from_bits(u64::MAX).to_bits();
    let from_first = all >> (u32::from(first) & highest);
    let to_last = all << (highest - (u32::from(last) & highest));
    W::from_bits(if u32::from(first) & highest <= u32::from(last) & highest {
        from_first & to_last
    } else {
        from_first | to_last
    })
}

/// `RISBG`, `RISBGN`, `RISBHG`, `RISBLG`: rotates the second operand, and inserts the
/// selected bits into the first operand.
///
/// - `W`: the part of the first operand that the instruction changes.
/// - `CONDITION`: true to set the condition code.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The high bit of `i4` sets the other bits to zero.
pub fn rotate_then_insert<A: Arch, W: Word, const CONDITION: bool>(
    cpu: &mut Cpu<A>,
    op: RieF,
) -> Result<(), Trap> {
    let selected = selection::<W>(op.i3, op.i4);
    let rotated = cpu.register::<u64>(op.r2).rotate_left(u32::from(op.i5) & 63);
    let others =
        if op.i4 & 0x80 == 0 { cpu.register::<W>(op.r1).and(selected.not()) } else { W::default() };
    let value = W::from_register(rotated).and(selected).or(others);
    cpu.set_register(op.r1, value);
    if CONDITION {
        cpu.psw.condition = sign_condition(value);
    }
    Ok(())
}

/// Makes a handler that rotates the second operand, and combines the selected bits
/// with the first operand: `RNSBG`, `ROSBG`, `RXSBG`. If the high bit of `i3` is one,
/// the instruction only sets the condition code.
///
/// - `operation`: calculates the new bits from the bits of the two operands.
pub fn rotate_then_combine<A: Arch>(
    operation: impl Fn(u64, u64) -> u64 + Copy + 'static,
) -> impl Handler<A, RieF> {
    move |cpu: &mut Cpu<A>, op: RieF| {
        let selected: u64 = selection(op.i3, op.i4);
        let rotated = cpu.register::<u64>(op.r2).rotate_left(u32::from(op.i5) & 63);
        let first: u64 = cpu.register(op.r1);
        let result = operation(first, rotated) & selected;
        cpu.psw.condition = u8::from(result != 0);
        if op.i3 & 0x80 == 0 {
            cpu.set_register(op.r1, first & !selected | result);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operand::HighWord;

    #[test]
    fn a_selection_can_continue_at_the_left() {
        assert_eq!(selection::<u64>(0, 63), u64::MAX);
        assert_eq!(selection::<u64>(8, 15), 0x00FF_0000_0000_0000);
        assert_eq!(selection::<u64>(60, 3), 0xF000_0000_0000_000F);
        // The instructions for 32 bits ignore the high bit of each number.
        assert_eq!(selection::<u32>(32 + 28, 31), 0xF);
        assert_eq!(selection::<HighWord>(28, 3), HighWord(0xF000_000F));
    }
}
