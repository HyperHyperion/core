// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Calculations with packed decimal numbers.

use super::{C, Control, POSITIVE_FIRST, POSITIVE_SECOND, operand};
use crate::arch::ZArch;
use crate::format::{VectorRegister, VriF, VriG};
use crate::instruction_set::Handler;
use crate::packed::{LongPacked, MAXIMUM_DIGITS, Packed};
use crate::program::{ProgramCode, Trap};
use crate::vector::{VectorInstaller, require};

/// Adds the instructions of the vector packed-decimal facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    // The immediate byte contains the number of digits in the result.
    set.add(0xE671, "VAP", arithmetic::<false>(|a, b, _| Ok((a + b).into())));
    set.add(0xE673, "VSP", arithmetic::<false>(|a, b, _| Ok((a - b).into())));
    set.add(0xE678, "VMP", arithmetic::<false>(|a, b, _| Ok(LongPacked::product(a, b))));
    set.add(0xE67A, "VDP", arithmetic::<false>(|a, b, _| Ok((a / divisor(b)?).into())));
    set.add(0xE67B, "VRP", arithmetic::<false>(|a, b, _| Ok((a % divisor(b)?).into())));
    // The immediate byte contains the number of digits in a shift.
    set.add(
        0xE679,
        "VMSP",
        arithmetic::<true>(|a, b, count| Ok(LongPacked::product(a, b).shift_right(count))),
    );
    set.add(
        0xE67E,
        "VSDP",
        arithmetic::<true>(|a, b, count| Ok(LongPacked::shifted_quotient(a, count, divisor(b)?))),
    );
    set.add(0xE659, "VSRP", |cpu: &mut C, op: VriG| {
        let control = Control::with_digits(cpu, op.i3, op.m5.number())?;
        // The first bit selects the rounding. The other bits are a signed number.
        let shift = (op.i4 << 1) as i8 >> 1;
        shift_and_round(cpu, op.v1, op.v2, control, shift, op.i4 & 0x80 != 0)
    });
}

/// Adds the instruction of the second enhancement facility.
///
/// - `set`: receives the instruction.
pub fn install_enhancements_2(set: &mut VectorInstaller<'_>) {
    set.add(0xE672, "VSRPR", |cpu: &mut C, op: VriF| {
        const ROUND: u8 = 0x40;
        let control = Control::with_digits(cpu, op.i4 & !ROUND, op.m5.number())?;
        let shift = cpu.vector(op.v3).element::<u8>(7) as i8;
        shift_and_round(cpu, op.v1, op.v2, control, shift, op.i4 & ROUND != 0)
    });
}

/// Returns a divisor. Zero causes an exception.
///
/// - `number`: the divisor.
fn divisor(number: Packed) -> Result<Packed, Trap> {
    if number.is_zero() { Err(ProgramCode::DECIMAL_DIVIDE.into()) } else { Ok(number) }
}

/// Makes the handler of an instruction that calculates a number from two numbers.
///
/// - `SHIFT`: true if the immediate byte contains the number of digits in a shift, and not in
///   the result. The result has 31 digits.
/// - `operation`: calculates the result from the two numbers and the number of digits in the
///   shift.
fn arithmetic<const SHIFT: bool>(
    operation: impl Fn(Packed, Packed, u32) -> Result<LongPacked, Trap> + Copy + 'static,
) -> impl Handler<ZArch, VriF> {
    move |cpu: &mut C, op: VriF| {
        let mut control = Control::new(cpu, op.i4, op.m5.number())?;
        let shift = control.count;
        if SHIFT {
            control.count = MAXIMUM_DIGITS;
        }
        require(control.count != 0)?;
        let first = operand(cpu, op.v2, control.has(POSITIVE_FIRST))?;
        let second = operand(cpu, op.v3, control.has(POSITIVE_SECOND))?;
        let result = operation(first, second, shift)?;
        control.complete(cpu, op.v1, result, |condition| condition)
    }
}

/// `VSRP`, `VSRPR`: moves the digits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `target`, `source`: the registers.
/// - `control`: the fields that control the result.
/// - `shift`: the number of digits to shift to the left. A negative number shifts to the
///   right.
/// - `rounds`: true to round the result of a shift to the right.
fn shift_and_round(
    cpu: &mut C,
    target: VectorRegister,
    source: VectorRegister,
    control: Control,
    shift: i8,
    rounds: bool,
) -> Result<(), Trap> {
    let number = operand(cpu, source, control.has(POSITIVE_FIRST))?;
    let count = u32::from(shift.unsigned_abs());
    let result = if shift >= 0 {
        LongPacked::from(number).shift_left(count.min(MAXIMUM_DIGITS))
    } else {
        number.shift_right(count.min(MAXIMUM_DIGITS + 1), if rounds { 5 } else { 0 }).into()
    };
    control.complete(cpu, target, result, |condition| condition)
}
