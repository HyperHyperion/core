// SPDX-License-Identifier: QPL-1.0
// DFP.C        (C) Copyright Roger Bowler, 2007-2012
//              (C) and others 2024
// Translated to Rust from dfp.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that convert decimal digits in general registers or in storage.

use crate::access::Access;
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::float::decimal::{DecimalFloat, Number};
use crate::float::read_checked;
use crate::float::wide::Wide;
use crate::format::{Register, Rre, RrfE, RslB};
use crate::packed::{
    MINUS, MINUS_SIGNS, PLUS, digits_of_integer, integer_of_digits, with_empty_zones, without_zones,
};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;

/// A plus sign that a mask can select.
const OTHER_PLUS: u8 = 0x0F;

/// Makes a finite number with the exponent zero, or a data exception.
///
/// - `S`: the size of the number.
/// - `digits`: the digits.
/// - `sign`: the sign, or no sign. A sign that is not valid causes a data exception.
fn number_of_digits<S: DecimalFloat>(digits: Wide, sign: Option<u8>) -> Result<Number, Trap> {
    if sign.is_some_and(|sign| sign <= 9) {
        return Err(ProgramCode::DATA.into());
    }
    let negative = sign.is_some_and(|sign| MINUS_SIGNS.contains(&sign));
    Ok(Number::finite(negative, integer_of_digits(digits, S::PRECISION)?, 0))
}

/// Selects the sign of a result.
///
/// - `negative`: true if the sign is minus.
/// - `has_other_plus`: true to use the second form of the plus sign.
const fn sign_digit(negative: bool, has_other_plus: bool) -> u8 {
    match (negative, has_other_plus) {
        (true, _) => MINUS,
        (false, true) => OTHER_PLUS,
        (false, false) => PLUS,
    }
}

/// `CDSTR`, `CXSTR`, `CDUTR`, `CXUTR`: converts packed digits in one general register, or in
/// a pair of them for an extended number.
///
/// - `S`: the size of the result.
/// - `SIGNED`: true if the last four bits are a sign.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the general register.
pub fn from_registers<S: DecimalFloat, const SIGNED: bool>(
    cpu: &mut Cpu<ZArch>,
    op: Rre,
) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let low = |register| u128::from(cpu.register::<u64>(register));
    let all = if is_extended::<S>() {
        cpu.require_even(op.r2)?;
        low(op.r2) << 64 | low(op.r2.next())
    } else {
        low(op.r2)
    };
    let (low, sign) = if SIGNED { (all >> 4, Some(all as u8 & 0x0F)) } else { (all, None) };
    let number = number_of_digits::<S>(Wide { high: 0, low }, sign)?;
    S::pack(number).write(cpu, op.r1);
    Ok(())
}

/// Returns true if numbers of a size use pairs of registers.
///
/// - `S`: the size.
const fn is_extended<S: DecimalFloat>() -> bool {
    S::PRECISION > 16
}

/// `CSDTR`, `CSXTR`: writes the digits and the sign of a number to general registers.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The last bit of `m4` selects the plus sign.
pub fn to_signed_registers<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfE) -> Result<(), Trap> {
    let number = operand_for_registers::<S>(cpu, op.r1, op.r2)?;
    let sign = sign_digit(number.negative, op.m4.number() & 1 != 0);
    let digits = digits_of_integer(number.coefficient).low << 4 | u128::from(sign);
    write_registers::<S>(cpu, op.r1, digits);
    Ok(())
}

/// `CUDTR`, `CUXTR`: writes the digits of a number to general registers.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn to_unsigned_registers<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    let number = operand_for_registers::<S>(cpu, op.r1, op.r2)?;
    write_registers::<S>(cpu, op.r1, digits_of_integer(number.coefficient).low);
    Ok(())
}

/// Examines the registers of an instruction that writes digits to general registers, and
/// reads the number.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `to`: the general register, or the first register of a pair.
/// - `from`: the register of the number.
fn operand_for_registers<S: DecimalFloat>(
    cpu: &Cpu<ZArch>,
    to: Register,
    from: Register,
) -> Result<Number, Trap> {
    cpu.require_decimal_float()?;
    let number = read_checked::<_, S>(cpu, from)?.unpack();
    if is_extended::<S>() {
        cpu.require_even(to)?;
    }
    Ok(number)
}

/// Writes one general register, or a pair of them for an extended number.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register, or the first register of the pair.
/// - `digits`: the digits. The result does not contain digits that do not fit.
fn write_registers<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, register: Register, digits: u128) {
    if is_extended::<S>() {
        cpu.set_register(register, (digits >> 64) as u64);
        cpu.set_register(register.next(), digits as u64);
    } else {
        cpu.set_register(register, digits as u64);
    }
}

/// The maximum number of bytes in storage.
const MAXIMUM_LENGTH: usize = 48;

/// The form of decimal digits in storage.
///
/// The functions use a buffer that is larger than the operand. The last byte of the operand
/// is the last byte of the buffer, and the other bytes are zero.
pub trait DigitFormat: 'static {
    /// The number of digits in one byte.
    const DIGITS: u32;

    /// Returns the maximum number of bytes.
    ///
    /// - `precision`: the number of digits in the floating-point number.
    fn maximum_length(precision: u32) -> u64;

    /// Returns the number of digits that an operand contains.
    ///
    /// - `length`: the number of bytes.
    /// - `is_signed`: true if the operand has a sign.
    fn capacity(length: u64, is_signed: bool) -> u32;

    /// Reads the digits and the sign.
    ///
    /// - `buffer`: the operand.
    /// - `is_signed`: true if the operand has a sign.
    fn read(buffer: &[u8; MAXIMUM_LENGTH], is_signed: bool) -> (Wide, Option<u8>);

    /// Writes the digits and the sign.
    ///
    /// - `digits`: the digits.
    /// - `sign`: the sign, or no sign.
    /// - `mask`: the mask of the instruction.
    fn write(digits: Wide, sign: Option<u8>, mask: u8) -> [u8; MAXIMUM_LENGTH];
}

/// Reads 16 bytes of a buffer.
///
/// - `buffer`: the buffer.
/// - `index`: the number of the part, 0 to 2.
fn part(buffer: &[u8; MAXIMUM_LENGTH], index: usize) -> u128 {
    u128::from_be_bytes(buffer.as_chunks().0[index])
}

/// Makes a buffer from three parts.
///
/// - `parts`: the parts.
fn buffer_of_parts(parts: [u128; 3]) -> [u8; MAXIMUM_LENGTH] {
    let mut buffer = [0; MAXIMUM_LENGTH];
    for (bytes, part) in buffer.as_chunks_mut().0.iter_mut().zip(parts) {
        *bytes = part.to_be_bytes();
    }
    buffer
}

/// Packed digits. Each byte contains two digits, and the sign is in the last four bits.
#[derive(Clone, Copy, Debug)]
pub struct Packed;

impl DigitFormat for Packed {
    const DIGITS: u32 = 2;

    fn maximum_length(precision: u32) -> u64 {
        // There is space for all digits and for a sign.
        u64::from(precision / 2 + 1)
    }

    fn capacity(length: u64, is_signed: bool) -> u32 {
        2 * length as u32 - u32::from(is_signed)
    }

    fn read(buffer: &[u8; MAXIMUM_LENGTH], is_signed: bool) -> (Wide, Option<u8>) {
        let (high, low) = (part(buffer, 1), part(buffer, 2));
        if !is_signed {
            return (Wide { high, low }, None);
        }
        (Wide { high: high >> 4, low: high << 124 | low >> 4 }, Some(low as u8 & 0x0F))
    }

    fn write(digits: Wide, sign: Option<u8>, _mask: u8) -> [u8; MAXIMUM_LENGTH] {
        let Wide { high, low } = digits;
        buffer_of_parts(match sign {
            None => [0, high, low],
            Some(sign) => [0, high << 4 | low >> 124, low << 4 | u128::from(sign)],
        })
    }
}

/// Zoned digits. Each byte contains one digit, and the sign is in the first four bits of the
/// last byte.
#[derive(Clone, Copy, Debug)]
pub struct Zoned;

impl DigitFormat for Zoned {
    const DIGITS: u32 = 1;

    fn maximum_length(precision: u32) -> u64 {
        precision.into()
    }

    fn capacity(length: u64, _is_signed: bool) -> u32 {
        length as u32
    }

    fn read(buffer: &[u8; MAXIMUM_LENGTH], is_signed: bool) -> (Wide, Option<u8>) {
        let [high, middle, low] =
            [0, 1, 2].map(|index| u128::from(without_zones(part(buffer, index))));
        let sign = is_signed.then(|| buffer[MAXIMUM_LENGTH - 1] >> 4);
        (Wide { high, low: middle << 64 | low }, sign)
    }

    fn write(digits: Wide, sign: Option<u8>, mask: u8) -> [u8; MAXIMUM_LENGTH] {
        /// The bit of the mask that selects the zones of the ASCII digits.
        const ASCII: u8 = 4;
        let zones = u128::MAX / 0xFF * if mask & ASCII != 0 { 0x30 } else { 0xF0 };
        let parts = [digits.high as u64, (digits.low >> 64) as u64, digits.low as u64];
        let mut buffer = buffer_of_parts(parts.map(|digits| with_empty_zones(digits) | zones));
        if let Some(sign) = sign {
            let last = &mut buffer[MAXIMUM_LENGTH - 1];
            *last = *last & 0x0F | sign << 4;
        }
        buffer
    }
}

/// The bit of the mask that shows that the operand in storage has a sign.
const SIGNED: u8 = 8;

/// Examines the registers and the length of an instruction that converts digits in storage.
///
/// - `S`: the size of the number.
/// - `D`: the form of the digits.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn require_length<S: DecimalFloat, D: DigitFormat>(cpu: &Cpu<ZArch>, op: RslB) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    if op.length > D::maximum_length(S::PRECISION) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    Ok(())
}

/// `CDZT`, `CXZT`, `CDPT`, `CXPT`: converts digits in storage to a number.
///
/// - `S`: the size of the number.
/// - `D`: the form of the digits.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn from_storage<S: DecimalFloat, D: DigitFormat>(
    cpu: &mut Cpu<ZArch>,
    op: RslB,
) -> Result<(), Trap> {
    /// The bit of the mask that ignores the sign of packed digits.
    const IGNORED_SIGN: u8 = 1;
    require_length::<S, D>(cpu, op)?;
    let mut buffer = [0; MAXIMUM_LENGTH];
    cpu.fetch_bytes(cpu.operand(op.a2), &mut buffer[MAXIMUM_LENGTH - op.length as usize..])?;
    let mask = op.m3.number();
    let (digits, sign) = D::read(&buffer, mask & SIGNED != 0);
    let sign = sign.filter(|_| D::DIGITS == 1 || mask & IGNORED_SIGN == 0);
    S::pack(number_of_digits::<S>(digits, sign)?).write(cpu, op.r1);
    Ok(())
}

/// `CZDT`, `CZXT`, `CPDT`, `CPXT`: writes the digits of a number to storage.
///
/// The condition code is 3 if the number is not finite, or if digits do not fit. An operation
/// that loses digits causes an interruption if the program mask permits.
///
/// - `S`: the size of the number.
/// - `D`: the form of the digits.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn to_storage<S: DecimalFloat, D: DigitFormat>(
    cpu: &mut Cpu<ZArch>,
    op: RslB,
) -> Result<(), Trap> {
    /// The bit of the mask that selects the second form of the plus sign.
    const SECOND_PLUS: u8 = 2;
    /// The bit of the mask that gives zero a plus sign.
    const POSITIVE_ZERO: u8 = 1;
    require_length::<S, D>(cpu, op)?;
    let number = S::read(cpu, op.r1).unpack();
    let mask = op.m3.number();
    let is_signed = mask & SIGNED != 0;
    let (digits, has_overflow) = number.last_digits(D::capacity(op.length, is_signed));

    let has_plus_sign = !number.negative || digits == 0 && mask & POSITIVE_ZERO != 0;
    let sign = is_signed.then(|| sign_digit(!has_plus_sign, mask & SECOND_PLUS != 0));
    let buffer = D::write(digits_of_integer(digits), sign, mask);
    let span = cpu.span(cpu.operand(op.a2), op.length, Access::Store)?;
    cpu.write_span(span, &buffer[MAXIMUM_LENGTH - op.length as usize..])?;

    let is_special = !number.is_finite();
    cpu.psw.condition = if is_special || has_overflow { 3 } else { number.condition() };
    if has_overflow && cpu.psw.program_mask & Psw::DECIMAL_OVERFLOW != 0 {
        return Err(ProgramCode::DECIMAL_OVERFLOW.into());
    }
    Ok(())
}
