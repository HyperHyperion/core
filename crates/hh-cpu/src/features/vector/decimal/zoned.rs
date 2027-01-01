// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Conversions between packed decimal numbers and zoned numbers. Each byte of a zoned number
//! has a zone and a digit. The zone of the last byte is the sign.

use super::{C, Control, POSITIVE_RESULT, SECOND_PLUS, condition_of, last_digits, set_digits};
use crate::float::wide::Wide;
use crate::format::{VriF, VrrK, Vsi};
use crate::packed::{MINUS_SIGNS, Packed, has_invalid_digit, with_empty_zones, without_zones};
use crate::program::{ProgramCode, Trap};
use crate::vector::{Vector, VectorInstaller, require};

/// The zone of all bytes except the last, in each byte of a vector.
const ZONES: u128 = u128::MAX / 0xFF * 0xF0;
/// The place of the sign in a zoned number.
const SIGN_SHIFT: u32 = 4;

/// The number of the last byte that `VPKZ` and `VUPKZ` can use.
const MAXIMUM_LAST_BYTE: u8 = 30;

/// The bit in a mask that stops the examination of the sign.
const ANY_SIGN: u8 = 8;
/// The bit in a mask that stops the examination of the digits and of the sign.
const ANY_DATA: u8 = 4;

/// Adds the instructions of the vector packed-decimal facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE634, "VPKZ", |cpu: &mut C, op: Vsi| {
        require(op.i3 <= MAXIMUM_LAST_BYTE)?;
        let mut zoned = [0; 32];
        cpu.fetch_bytes(cpu.operand(op.a2), &mut zoned[31 - usize::from(op.i3)..])?;
        let (digits, sign) = pack(halves(zoned));
        set_digits(cpu, op.v1, digits, sign);
        Ok(())
    });
    set.add(0xE63C, "VUPKZ", |cpu: &mut C, op: Vsi| {
        require(op.i3 <= MAXIMUM_LAST_BYTE)?;
        let zoned = unpack(cpu.vector(op.v1).bits()).map(u128::to_be_bytes);
        let bytes = &zoned.as_flattened()[31 - usize::from(op.i3)..];
        cpu.store_bytes(cpu.operand(op.a2), bytes)
    });
}

/// Adds the instructions of the second enhancement facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_2(set: &mut VectorInstaller<'_>) {
    set.add(0xE670, "VPKZR", pack_registers);
    set.add(0xE654, "VUPKZH", |cpu: &mut C, op: VrrK| {
        let [high, _] = examined_zoned(cpu, op)?;
        cpu.set_vector(op.v1, Vector::from_bits(high));
        Ok(())
    });
    set.add(0xE65C, "VUPKZL", |cpu: &mut C, op: VrrK| {
        let [_, low] = examined_zoned(cpu, op)?;
        let is_positive = op.m3.number() & POSITIVE_RESULT != 0;
        let sign = if is_positive { u128::from(SECOND_PLUS) << SIGN_SHIFT } else { 0 };
        cpu.set_vector(op.v1, Vector::from_bits(low | sign));
        Ok(())
    });
}

/// Divides 32 bytes into two integers.
///
/// - `bytes`: the bytes.
fn halves(bytes: [u8; 32]) -> [u128; 2] {
    let (halves, _) = bytes.as_chunks();
    [0, 1].map(|index| u128::from_be_bytes(halves[index]))
}

/// Returns the 32 digits and the sign of a zoned number.
///
/// - `zoned`: the two halves of the number.
fn pack(zoned: [u128; 2]) -> (u128, u8) {
    let [high, low] = zoned.map(|half| u128::from(without_zones(half)));
    (high << 64 | low, (zoned[1] >> SIGN_SHIFT) as u8 & 0x0F)
}

/// Returns the two halves of a zoned number. The first digit is zero.
///
/// - `packed`: a packed decimal number with 31 digits.
fn unpack(packed: u128) -> [u128; 2] {
    let digits = packed >> 4;
    let [high, low] = [digits >> 64, digits].map(|half| with_empty_zones(half as u64) | ZONES);
    // Replace the last zone with the sign.
    let other_signs = !packed & 0x0F;
    [high, low ^ other_signs << SIGN_SHIFT]
}

/// Examines the source of `VUPKZH` and `VUPKZL`. Returns the two halves of the zoned number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn examined_zoned(cpu: &C, op: VrrK) -> Result<[u128; 2], Trap> {
    let (packed, mask) = (cpu.vector(op.v2).bits(), op.m3.number());
    if mask & ANY_DATA == 0 {
        let ignored = if mask & ANY_SIGN != 0 { SECOND_PLUS } else { 0 };
        Packed::from_bits(packed | u128::from(ignored))?;
    }
    Ok(unpack(packed))
}

/// `VPKZR`: changes a zoned number in two registers into a packed decimal number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn pack_registers(cpu: &mut C, op: VriF) -> Result<(), Trap> {
    let control = Control::with_digits(cpu, op.i4, op.m5.number())?;
    let (all, sign) = pack([op.v2, op.v3].map(|register| cpu.vector(register).bits()));
    let (has_valid_digits, has_valid_sign) = (!has_invalid_digit(all), sign > 9);
    let accepts_digits = has_valid_digits || control.has(ANY_DATA);
    let accepts_sign = has_valid_sign || control.has(ANY_DATA) || control.has(ANY_SIGN);
    if !accepts_digits || !accepts_sign {
        return Err(ProgramCode::DATA.into());
    }

    let (digits, overflow) = last_digits(Wide::from(all), control.count);
    let sign = if control.has(POSITIVE_RESULT) { SECOND_PLUS } else { sign };
    set_digits(cpu, op.v1, digits, sign);
    let is_incorrect = overflow || !has_valid_digits || !has_valid_sign;
    let condition = condition_of(digits, MINUS_SIGNS.contains(&sign), is_incorrect);
    control.finish(cpu, condition, overflow)
}
