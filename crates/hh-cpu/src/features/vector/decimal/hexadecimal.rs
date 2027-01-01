// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Conversions between packed decimal numbers and hexadecimal floating-point numbers.

use super::{C, operand, set_digits};
use crate::float::hexadecimal::{EXCESS, HexFloat, Number, Shorten};
use crate::float::wide;
use crate::format::{VrrB, VrrJ};
use crate::packed::{LongPacked, MAXIMUM_DIGITS, MINUS, PLUS};
use crate::program::Trap;
use crate::vector::{Vector, VectorInstaller, with_element};

/// The bit in a mask that makes the instruction round the result.
const ROUND: u8 = 1;
/// The element of the third operand that contains the exponent of the scale factor.
const SCALE: usize = 7;
/// One more than the largest packed decimal number.
const LIMIT: u128 = 10_u128.pow(MAXIMUM_DIGITS);

/// Adds the instructions of the second enhancement facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE674, "VSCHP", |cpu: &mut C, op: VrrB| {
        let rounds = op.m5.number() & ROUND != 0;
        let result = with_element!(cpu, op.m4.number(), [u32 u64 u128], E => {
            let number = scaled_number(cpu, op)?;
            let result = E::pack_clean(shorten::<E>(number, rounds));
            Vector::default().with_element(0, result)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE67C, "VSCSHP", |cpu: &mut C, op: VrrB| {
        let number = scaled_number(cpu, op)?;
        let high = shorten::<u32>(number, false);
        // The digits that the short number does not have.
        let rest = Number {
            characteristic: number.characteristic - u32::DIGITS as i32,
            fraction: number.fraction << (4 * u32::DIGITS),
            ..number
        };
        let low = shorten::<u64>(normalize(rest), false);
        let result = Vector::default().with_element(0, u32::pack(high));
        cpu.set_vector(op.v1, result.with_element(1, u64::pack(low)));
        Ok(())
    });
    set.add(0xE67D, "VCSPH", |cpu: &mut C, op: VrrJ| {
        let number = cpu.vector(op.v2).bits().unpack();
        // The result is not predictable if the exponent of the scale factor is too large.
        let scale = 10_u128.pow(u32::from(cpu.vector(op.v3).element::<u8>(SCALE) & 0x1F));
        let integer = scaled_integer(number, scale, op.m4.number() & ROUND != 0);
        let digits = LongPacked::new(integer.into(), number.negative).digits.low;
        let sign = if number.negative { MINUS } else { PLUS };
        set_digits(cpu, op.v1, digits, sign);
        Ok(())
    });
}

/// Multiplies a packed decimal number by a power of ten. The result is an exact number. Its
/// fraction has 32 digits, and the first is not zero. If the number is zero, the result has
/// only zeros.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn scaled_number(cpu: &C, op: VrrB) -> Result<Number<u128>, Trap> {
    let integer = i128::from(operand(cpu, op.v2, false)?);
    // The result is not predictable if the exponent of the scale factor is too large.
    let scale = 10_u128.pow(u32::from(cpu.vector(op.v3).element::<u8>(SCALE) & 7));
    Ok(normalize(Number {
        negative: integer < 0,
        characteristic: EXCESS + u128::BITS as i32 / 4,
        fraction: integer.unsigned_abs() * scale,
    }))
}

/// Removes the zeros at the left of a fraction with 32 digits. The result has only zeros if the
/// fraction is zero.
///
/// - `number`: the number.
fn normalize(number: Number<u128>) -> Number<u128> {
    if number.fraction == 0 {
        return Number::default();
    }
    let zeros = number.fraction.leading_zeros() / 4;
    Number {
        characteristic: number.characteristic - zeros as i32,
        fraction: number.fraction << (4 * zeros),
        ..number
    }
}

/// Makes the fraction of a number shorter.
///
/// - `F`: the size of the result.
/// - `number`: a number that [`normalize`] returned.
/// - `rounds`: true to add one to the last digit if the first lost digit is 8 or more.
fn shorten<F: HexFloat>(number: Number<u128>, rounds: bool) -> Number<F>
where
    u128: Shorten<F>,
{
    let lost = u128::BITS - 4 * F::DIGITS;
    let mut fraction = number.fraction >> lost;
    let mut characteristic = number.characteristic;
    if rounds {
        fraction += number.fraction >> (lost - 1) & 1;
        // The sum can have one more digit. Then all other digits are zero.
        if fraction >> (4 * F::DIGITS) != 0 {
            fraction >>= 4;
            characteristic += 1;
        }
    }
    Number { negative: number.negative, characteristic, fraction: fraction.low() }
}

/// Multiplies a number by a scale factor, and changes its magnitude into an integer. It loses
/// the digits that do not fit in a packed decimal number.
///
/// - `number`: the number.
/// - `scale`: the scale factor, 10^31 or less.
/// - `rounds`: true to add one if the part after the point is one half or more.
fn scaled_integer(number: Number<u128>, scale: u128, rounds: bool) -> u128 {
    /// Multiplies two integers, and keeps the last decimal digits.
    fn multiply(first: u128, second: u128) -> u128 {
        wide::divide_long(wide::multiply(first, second), LIMIT).1
    }
    // The number of hexadecimal digits after the point.
    let after = EXCESS + u128::DIGITS as i32 - number.characteristic;
    if after > 0 {
        let bits = 4 * after as u32;
        let product = wide::multiply(number.fraction, scale);
        let integer = wide::divide_long(product >> bits, LIMIT).1;
        let half = (product >> (bits - 1)).low & 1;
        return integer + if rounds { half } else { 0 };
    }
    // Write zeros on the right of the integer. One multiplication can write 31 zeros.
    let zeros = after.unsigned_abs();
    let first = zeros.min(31);
    let scaled = multiply(number.fraction, scale);
    multiply(multiply(scaled, 1 << (4 * first)), 1 << (4 * (zeros - first)))
}
