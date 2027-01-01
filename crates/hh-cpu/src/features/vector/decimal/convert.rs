// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Conversions between binary integers and packed decimal numbers.

use super::{C, Control, POSITIVE_FIRST, SET_CONDITION, operand, set_digits};
use super::{ENHANCEMENTS_1, ENHANCEMENTS_3};
use crate::float::wide::Wide;
use crate::format::{VectorRegister, VriH, VriI, VriJ, VrrI, VrrK};
use crate::packed::{LongPacked, MINUS, PLUS, has_invalid_digit};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::vector::{Vector, VectorInstaller, require};

/// The bit in the mask of a conversion from binary that makes the source unsigned.
const UNSIGNED_SOURCE: u8 = 8;
/// The bit in the mask of a conversion to binary that makes the result unsigned.
const UNSIGNED_RESULT: u8 = 2;

/// Adds the instructions of the vector packed-decimal facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE650, "VCVB", |cpu: &mut C, op: VrrI| {
        let (value, overflow) = to_binary(cpu, op, u32::BITS)?;
        cpu.set_register(op.r1, value as u32);
        trap_on_overflow(cpu, overflow)
    });
    set.add(0xE652, "VCVBG", |cpu: &mut C, op: VrrI| {
        let (value, overflow) = to_binary(cpu, op, u64::BITS)?;
        cpu.set_register(op.r1, value);
        trap_on_overflow(cpu, overflow)
    });
    set.add(0xE658, "VCVD", |cpu: &mut C, op: VriI| {
        let value: u32 = cpu.register(op.r2);
        let control = Control::with_digits(cpu, op.i3, op.m4.number())?;
        from_binary(cpu, op.v1, control, value.into(), (value as i32).into())
    });
    set.add(0xE65A, "VCVDG", |cpu: &mut C, op: VriI| {
        let value: u64 = cpu.register(op.r2);
        let control = Control::with_digits(cpu, op.i3, op.m4.number())?;
        from_binary(cpu, op.v1, control, value.into(), (value as i64).into())
    });
    set.add(0xE649, "VLIP", |cpu: &mut C, op: VriH| {
        if has_invalid_digit(op.i2.into()) {
            return Err(ProgramCode::DATA.into());
        }
        // The first bit selects the sign. The other bits are the number of zeros on the right.
        let sign = if op.i3 & 8 != 0 { MINUS } else { PLUS };
        set_digits(cpu, op.v1, u128::from(op.i2) << (4 * (op.i3 & 7)), sign);
        Ok(())
    });
}

/// Adds the instructions of the third enhancement facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_3(set: &mut VectorInstaller<'_>) {
    set.add(0xE64E, "VCVBQ", |cpu: &mut C, op: VrrK| {
        let value = integer(cpu, op.v2, op.m3.number())?;
        cpu.set_vector(op.v1, Vector::from_bits(value as u128));
        Ok(())
    });
    set.add(0xE64A, "VCVDQ", |cpu: &mut C, op: VriJ| {
        let value = cpu.vector(op.v2).bits();
        let control = Control::with_digits(cpu, op.i3, op.m4.number())?;
        from_binary(cpu, op.v1, control, value, value as i128)
    });
}

/// Reads a packed decimal number from a register, and changes it into an integer.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `mask`: the mask of the instruction.
fn integer(cpu: &C, register: VectorRegister, mask: u8) -> Result<i128, Trap> {
    // The CPU examines the sign also for an unsigned result.
    let value = i128::from(operand(cpu, register, mask & POSITIVE_FIRST != 0)?);
    Ok(if mask & UNSIGNED_RESULT != 0 { value.abs() } else { value })
}

/// Does the work of `VCVB` and `VCVBG`, except that it does not write the result and does not
/// cause an interruption. Returns the low bits of the result. Also returns true if the result
/// has more bits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `bits`: the number of bits in the result.
fn to_binary(cpu: &mut C, op: VrrI, bits: u32) -> Result<(u64, bool), Trap> {
    const IGNORE_OVERFLOW: u8 = 8;
    const ZERO_AFTER_OVERFLOW: u8 = 4;
    let (mask, options) = (op.m3.number(), op.m4.number());
    let instructions = cpu.instructions();
    require(options & IGNORE_OVERFLOW == 0 || instructions.has_facility(ENHANCEMENTS_1))?;
    let clears = options & ZERO_AFTER_OVERFLOW != 0 && instructions.has_facility(ENHANCEMENTS_3);

    let value = integer(cpu, op.v2, mask)?;
    let range = if mask & UNSIGNED_RESULT != 0 {
        0..1 << bits
    } else {
        -(1_i128 << (bits - 1))..1 << (bits - 1)
    };
    let overflow = !range.contains(&value);
    if mask & SET_CONDITION != 0 {
        cpu.psw.condition = if overflow { 3 } else { 0 };
    }
    let result = if overflow && clears { 0 } else { value as u64 };
    Ok((result, overflow && options & IGNORE_OVERFLOW == 0))
}

/// Causes an interruption for an overflow of `VCVB` and `VCVBG` if the program mask permits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `overflow`: true if there is an overflow that the instruction does not ignore.
fn trap_on_overflow(cpu: &C, overflow: bool) -> Result<(), Trap> {
    cpu.trap_if(overflow, Psw::FIXED_POINT_OVERFLOW, ProgramCode::FIXED_POINT_OVERFLOW)
}

/// Changes an integer into a packed decimal number, and writes it to a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `control`: the fields that control the result.
/// - `unsigned`, `signed`: the integer without and with a sign. The mask selects one of them.
fn from_binary(
    cpu: &mut C,
    register: VectorRegister,
    control: Control,
    unsigned: u128,
    signed: i128,
) -> Result<(), Trap> {
    let (magnitude, negative) = if control.has(UNSIGNED_SOURCE) {
        (unsigned, false)
    } else {
        (signed.unsigned_abs(), signed < 0)
    };
    let number = LongPacked::new(Wide::from(magnitude), negative);
    // The condition code shows only an overflow.
    control.complete(cpu, register, number, |condition| if condition == 3 { 3 } else { 0 })
}
