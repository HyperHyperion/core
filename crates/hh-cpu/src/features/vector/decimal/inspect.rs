// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions that compare and examine packed decimal numbers and zoned numbers, and that
//! change their signs.

use super::{
    C, Control, ENHANCEMENTS_1, ENHANCEMENTS_3, POSITIVE_FIRST, POSITIVE_SECOND, SECOND_PLUS,
    SET_CONDITION, condition_of, last_digits, operand, set_digits,
};
use crate::float::wide::Wide;
use crate::format::{VriG, VriL, VrrG, VrrH, VrrK};
use crate::operation::compare_logical;
use crate::packed::{MINUS, MINUS_SIGNS, PLUS, Packed, has_invalid_digit};
use crate::program::{ProgramCode, Trap};
use crate::vector::{Vector, VectorInstaller, require};

/// Adds the instructions of the vector packed-decimal facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE677, "VCP", |cpu: &mut C, op: VrrH| {
        let mask = op.m3.number();
        let first = operand(cpu, op.v1, mask & POSITIVE_FIRST != 0)?;
        let second = operand(cpu, op.v2, mask & POSITIVE_SECOND != 0)?;
        cpu.psw.condition = compare_logical(first, second);
        Ok(())
    });
    set.add(0xE65F, "VTP", test_packed);
    set.add(0xE65B, "VPSOP", change_sign);
}

/// Adds the instruction of the second enhancement facility.
///
/// - `set`: receives the instruction.
pub fn install_enhancements_2(set: &mut VectorInstaller<'_>) {
    set.add(0xE651, "VCLZDP", count_zeros);
}

/// Adds the instruction of the third enhancement facility.
///
/// - `set`: receives the instruction.
pub fn install_enhancements_3(set: &mut VectorInstaller<'_>) {
    set.add(0xE67F, "VTZ", test_zoned);
}

/// The signs that `VTP` and `VTZ` accept. The sign-test control selects a line. The second
/// column is for a number in which all digits are zero. The bit `1 << sign` is one for each
/// sign that is valid.
const VALID_SIGNS: [[u16; 2]; 8] = {
    /// Makes a set of signs.
    const fn signs(mut list: &[u8]) -> u16 {
        let mut set = 0;
        while let [sign, rest @ ..] = list {
            set |= 1 << *sign;
            list = rest;
        }
        set
    }
    const ALL: u16 = signs(&[0xA, 0xB, 0xC, 0xD, 0xE, 0xF]);
    [
        [ALL, ALL],
        [ALL, signs(&[0xA, 0xC, 0xE, 0xF])],
        [signs(&[0xC, 0xD]), signs(&[0xC, 0xD])],
        [signs(&[0xC, 0xD]), signs(&[0xC])],
        [signs(&[0xF]), signs(&[0xF])],
        [signs(&[0xF]), signs(&[0xF])],
        [signs(&[0xC, 0xD, 0xF]), signs(&[0xC, 0xD, 0xF])],
        [signs(&[0xC, 0xD, 0xF]), signs(&[0xC, 0xF])],
    ]
};

/// The sign-test control in the immediate operand of `VTP` and `VTZ`.
///
/// - `immediate`: the immediate operand.
const fn sign_test(immediate: u16) -> usize {
    (immediate >> 5 & 7) as usize
}

/// Returns the condition code of `VTP` and `VTZ`.
///
/// - `has_valid_digits`, `has_valid_sign`: the results of the tests.
fn condition_of_test(has_valid_digits: bool, has_valid_sign: bool) -> u8 {
    u8::from(!has_valid_digits) << 1 | u8::from(!has_valid_sign)
}

/// `VTP`: examines the digits and the sign of a packed decimal number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn test_packed(cpu: &mut C, op: VrrG) -> Result<(), Trap> {
    const ENHANCED: u16 = 0x8000;
    const PADDING: u16 = 0x4000;
    let bits = cpu.vector(op.v1).bits();
    let (digits, sign) = (bits >> 4, bits as u8 & 0x0F);
    let (has_valid_digits, signs) =
        if op.i2 & ENHANCED != 0 && cpu.instructions().has_facility(ENHANCEMENTS_3) {
            // Examine only the last digits.
            let count = u32::from(op.i2 & 0x1F);
            let examined = digits & ((1 << (4 * count)) - 1);
            // If the number of digits is even, the first byte also contains another digit.
            let has_padding = op.i2 & PADDING != 0 && count != 0 && count.is_multiple_of(2);
            let padding = if has_padding { digits >> (4 * count) & 0x0F } else { 0 };
            let is_zero = count != 0 && examined == 0;
            let signs = VALID_SIGNS[sign_test(op.i2)][usize::from(is_zero)];
            (!has_invalid_digit(examined) && padding == 0, signs)
        } else {
            (!has_invalid_digit(digits), VALID_SIGNS[0][0])
        };
    cpu.psw.condition = condition_of_test(has_valid_digits, signs >> sign & 1 != 0);
    Ok(())
}

/// `VTZ`: examines the digits and the sign of a zoned number in two registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn test_zoned(cpu: &mut C, op: VriL) -> Result<(), Trap> {
    const SEPARATE_SIGN: u16 = 0x4000;
    const LEADING_SIGN: u16 = 0x2000;
    /// The separate signs.
    const SPACE: u8 = 0x40;
    const ZONED_PLUS: u8 = 0x4E;
    const ZONED_MINUS: u8 = 0x60;

    let count = usize::from(op.i3 & 0x1F);
    require(count != 0)?;
    let is_separate = op.i3 & SEPARATE_SIGN != 0;
    let is_leading = op.i3 & LEADING_SIGN != 0;
    let source = [op.v1, op.v2].map(|register| cpu.vector(register).bits().to_be_bytes());
    let number = &source.as_flattened()[32 - count - usize::from(is_separate)..];

    // Divide the number into the byte with the sign and the other bytes.
    let (sign, digits) = if is_leading {
        (number[0], &number[1..])
    } else {
        (number[number.len() - 1], &number[..number.len() - 1])
    };
    // Only a number with an embedded sign at the end can start with spaces.
    let without_spaces = usize::from(op.i3 >> 8 & 0x1F);
    let spaces = if is_separate || is_leading { 0 } else { count.saturating_sub(without_spaces) };
    let is_valid = |(index, &byte): (usize, &u8)| {
        matches!(byte, 0xF0..=0xF9) || index < spaces && byte == SPACE
    };
    let mut has_valid_digits = digits.iter().enumerate().all(is_valid);
    let mut is_zero = digits.iter().all(|&byte| byte == 0xF0);
    let test = sign_test(op.i3);
    let has_valid_sign = if is_separate {
        // A zero must not have a minus sign if the line in the table does not accept it.
        let accepts_minus = !is_zero || VALID_SIGNS[test][1] >> MINUS & 1 != 0;
        sign == ZONED_PLUS || sign == ZONED_MINUS && accepts_minus
    } else {
        has_valid_digits &= sign & 0x0F <= 9;
        is_zero &= sign & 0x0F == 0;
        VALID_SIGNS[test][usize::from(is_zero)] >> (sign >> 4) & 1 != 0
    };
    cpu.psw.condition = condition_of_test(has_valid_digits, has_valid_sign);
    Ok(())
}

/// `VCLZDP`: counts the zeros on the left of the number.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn count_zeros(cpu: &mut C, op: VrrK) -> Result<(), Trap> {
    const ANY_DATA: u8 = 4;
    const NEGATIVE_ZERO: u8 = 2;
    let (bits, mask) = (cpu.vector(op.v2).bits(), op.m3.number());
    let number = Packed::from_bits(bits);
    if mask & ANY_DATA == 0 {
        number?;
    }
    if mask & SET_CONDITION != 0 {
        cpu.psw.condition = match number {
            Err(_) => 3,
            // A minus sign of zero is important only if the program wants it.
            Ok(number) if number.is_zero() => {
                u8::from(mask & NEGATIVE_ZERO != 0 && number.is_negative())
            }
            Ok(number) => condition_of(1, number.is_negative(), false),
        };
    }
    // The sign is not a digit, and it stops the count after 31 digits.
    let count = ((bits | 0x0F).leading_zeros() / 4) as u8;
    cpu.set_vector(op.v1, Vector::default().with_element(7, count));
    Ok(())
}

/// `VPSOP`: copies a number, and changes its sign.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn change_sign(cpu: &mut C, op: VriG) -> Result<(), Trap> {
    let control = Control::with_digits(cpu, op.i3, op.m5.number() & SET_CONDITION)?;
    let has = |bit: u8, facility| op.i4 & bit != 0 && cpu.instructions().has_facility(facility);
    let accepts_digits = has(0x80, ENHANCEMENTS_1);
    let keeps_negative_zero = has(0x40, ENHANCEMENTS_1);
    let keeps_sign = has(0x10, ENHANCEMENTS_3);
    let uses_second_plus = op.i4 & 0x02 != 0;
    let examines_forced_sign = op.i4 & 0x01 != 0;

    let bits = cpu.vector(op.v2).bits();
    let (all, source_sign) = (bits >> 4, bits as u8 & 0x0F);
    let source_is_negative = MINUS_SIGNS.contains(&source_sign);
    let source_is_valid = source_sign > 9;
    // The result has the sign of the source, the opposite sign, or always the same sign.
    let (mut negative, examines_sign) = match op.i4 >> 2 & 3 {
        0 => (source_is_negative, !accepts_digits),
        1 => (!source_is_negative, true),
        2 => (false, examines_forced_sign),
        _ => (true, examines_forced_sign),
    };
    if !accepts_digits && has_invalid_digit(all) || examines_sign && !source_is_valid {
        return Err(ProgramCode::DATA.into());
    }

    let (digits, overflow) = last_digits(Wide::from(all), control.count);
    let copies_sign = op.i4 >> 2 & 3 == 0 && (keeps_sign || !source_is_valid);
    let sign = if copies_sign {
        source_sign
    } else {
        negative &= digits != 0 || keeps_negative_zero;
        match (negative, uses_second_plus) {
            (true, _) => MINUS,
            (false, true) => SECOND_PLUS,
            (false, false) => PLUS,
        }
    };
    set_digits(cpu, op.v1, digits, sign);
    control.finish(cpu, condition_of(digits, negative, overflow), overflow)
}
