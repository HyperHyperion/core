// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Operations on integers that are not the same for all elements.

use super::C;
use crate::format::{Register, VrrA, VrrC, VrrD};
use crate::program::{ProgramCode, Trap};
use crate::vector::{
    Element, Narrow, Vector, VectorInstaller, carryless_multiply, require, with_element,
};

/// The vector-processing exception for a divisor that is zero, or a quotient that does not
/// fit.
const INTEGER_DIVIDE: u8 = 8;

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE764, "VSUM", |cpu: &mut C, op: VrrC| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let sum = with_element!(cpu, op.m4.number(), [u8 u16], E => sum_across::<E, u32>(a, b));
        cpu.set_vector(op.v1, sum);
        Ok(())
    });
    set.add(0xE765, "VSUMG", |cpu: &mut C, op: VrrC| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let sum = with_element!(cpu, op.m4.number(), [u16 u32], E => sum_across::<E, u64>(a, b));
        cpu.set_vector(op.v1, sum);
        Ok(())
    });
    set.add(0xE767, "VSUMQ", |cpu: &mut C, op: VrrC| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let sum = with_element!(cpu, op.m4.number(), [u32 u64], E => sum_across::<E, u128>(a, b));
        cpu.set_vector(op.v1, sum);
        Ok(())
    });
    set.add(0xE766, "VCKSM", checksum);
    set.add(0xE7B4, "VGFM", |cpu: &mut C, op: VrrC| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let sum = carryless_sum(op.m4, a, b)?;
        cpu.set_vector(op.v1, sum);
        Ok(())
    });
    set.add(0xE7BC, "VGFMA", |cpu: &mut C, op: VrrD| {
        let [a, b, c] = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register));
        let sum = carryless_sum(op.m5, a, b)?;
        cpu.set_vector(op.v1, sum.zip::<u64>(c, |sum, c| sum ^ c));
        Ok(())
    });
    set.add(0xE7DB, "VEC", |cpu: &mut C, op: VrrA| {
        let [a, b] = [cpu.vector(op.v1), cpu.vector(op.v2)];
        cpu.psw.condition = with_element!(cpu, op.m3.number(), [i8 i16 i32 i64; 198: i128], E => {
            compare_element::<E>(a, b)
        });
        Ok(())
    });
    set.add(0xE7D9, "VECL", |cpu: &mut C, op: VrrA| {
        let [a, b] = [cpu.vector(op.v1), cpu.vector(op.v2)];
        cpu.psw.condition = with_element!(cpu, op.m3.number(), [u8 u16 u32 u64; 198: u128], E => {
            compare_element::<E>(a, b)
        });
        Ok(())
    });
    set.add(0xE7D8, "VTM", test_under_mask);
}

/// Adds the instructions of the first vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_1(set: &mut VectorInstaller<'_>) {
    set.add(0xE7B8, "VMSL", multiply_sum);
}

/// Adds the instructions of the third vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_3(set: &mut VectorInstaller<'_>) {
    /// Adds one instruction that divides.
    macro_rules! division {
        ($($code:literal $mnemonic:literal [$($type:ident)*] $operation:ident;)*) => {$(
            set.add($code, $mnemonic, |cpu: &mut C, op: VrrC| {
                let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
                let ignores_exceptions = op.m5.number() & 8 != 0;
                let result = with_element!(cpu, op.m4.number(), [$($type)*], E => {
                    divide(a, b, ignores_exceptions, E::$operation)?
                });
                cpu.set_vector(op.v1, result);
                Ok(())
            });
        )*};
    }
    division! {
        0xE7B0 "VDL" [u32 u64 u128] checked_div;
        0xE7B1 "VRL" [u32 u64 u128] checked_rem;
        0xE7B2 "VD" [i32 i64 i128] checked_div;
        0xE7B3 "VR" [i32 i64 i128] checked_rem;
    }
}

/// Returns the condition code for a vector in which each element is a true or false value: 0
/// if all are true, 1 if some are true, and 3 if none is true.
///
/// - `mask`: the vector.
#[inline(always)]
pub fn condition_of_mask(mask: Vector) -> u8 {
    match mask.bits() {
        u128::MAX => 0,
        0 => 3,
        _ => 1,
    }
}

/// Adds small elements. Each element of the result is the sum of all small elements of the
/// first vector in its place, and the last small element of the second vector.
///
/// - `E`: the type of the small elements.
/// - `W`: the type of the sums.
/// - `a`, `b`: the vectors.
#[inline(always)]
fn sum_across<E: Element, W: Element>(a: Vector, b: Vector) -> Vector {
    let small = W::ONES >> (W::BITS - E::BITS);
    a.zip::<W>(b, |a, b| {
        (0..W::BITS / E::BITS)
            .map(|index| a >> (index * E::BITS) & small)
            .fold(b & small, W::wrapping_add)
    })
}

/// `VCKSM`: adds the words of the second operand to a checksum. A carry out of the left bit
/// goes into the right bit.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn checksum(cpu: &mut C, op: VrrC) -> Result<(), Trap> {
    let [words, start] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    let sum: u64 = (0..4).map(|index| u64::from(words.element::<u32>(index))).sum::<u64>()
        + u64::from(start.element::<u32>(1));
    let folded = (sum >> 32) + (sum & 0xFFFF_FFFF);
    let result = (folded >> 32) as u32 + folded as u32;
    cpu.set_vector(op.v1, Vector::default().with_element(1, result));
    Ok(())
}

/// Multiplies the even and the odd elements without carries, and returns the exclusive OR of
/// the two products.
///
/// - `size`: the size code of the factors. The products have double this size.
/// - `a`, `b`: the vectors.
#[inline(always)]
fn carryless_sum(size: Register, a: Vector, b: Vector) -> Result<Vector, Trap> {
    Ok(match size.number() {
        u8::SIZE_CODE => small_carryless_sum::<u16>(a, b),
        u16::SIZE_CODE => small_carryless_sum::<u32>(a, b),
        u32::SIZE_CODE => large_carryless_sum::<u64>(a, b),
        u64::SIZE_CODE => large_carryless_sum::<u128>(a, b),
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    })
}

/// Calculates all products together, and uses one bit of each factor at a time.
///
/// - `W`: the type of the products.
/// - `a`, `b`: see [`carryless_sum`].
#[inline(always)]
fn small_carryless_sum<W: Element>(a: Vector, b: Vector) -> Vector {
    let half = W::BITS / 2;
    a.zip::<W>(b, |a, b| {
        (0..half).fold(W::default(), |sum, bit| {
            // All bits of a mask are equal to one bit of `b`.
            let odd = (b >> bit & W::flag(true)).wrapping_neg();
            let even = (b >> (half + bit) & W::flag(true)).wrapping_neg();
            sum ^ (a.odd_half() << bit & odd) ^ (a.even_half() << bit & even)
        })
    })
}

/// Calculates one product at a time, with the instruction of the host if it has one.
///
/// - `W`: the type of the products.
/// - `a`, `b`: see [`carryless_sum`].
#[inline(always)]
fn large_carryless_sum<W: Element>(a: Vector, b: Vector) -> Vector {
    let product = |a: W, b: W| carryless_multiply(a.zero_extend() as u64, b.zero_extend() as u64);
    a.zip::<W>(b, |a, b| {
        W::truncate(product(a.even_half(), b.even_half()) ^ product(a.odd_half(), b.odd_half()))
    })
}

/// Compares the last element of the left half of two vectors, or the one quadword. It
/// returns the condition code.
///
/// - `a`, `b`: the vectors.
#[inline(always)]
fn compare_element<E: Element>(a: Vector, b: Vector) -> u8 {
    let index = (E::COUNT - 1) / 2;
    let [a, b] = [a, b].map(|vector| vector.element::<E>(index));
    u8::from(a < b) | u8::from(a > b) << 1
}

/// `VTM`: examines the bits that a mask selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The second operand is the mask.
fn test_under_mask(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let [value, mask] = [cpu.vector(op.v1).bits(), cpu.vector(op.v2).bits()];
    cpu.psw.condition = match value & mask {
        0 => 0,
        selected if selected == mask => 3,
        _ => 1,
    };
    Ok(())
}

/// `VMSL`: multiplies two pairs of doublewords, and adds the products and a quadword. The
/// instruction can double each product.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn multiply_sum(cpu: &mut C, op: VrrD) -> Result<(), Trap> {
    require(op.m5.number() == u64::SIZE_CODE)?;
    let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    let product = |index| a.element::<u64>(index).to_wide() * b.element::<u64>(index).to_wide();
    let mask = op.m6.number();
    let even = product(0) << (mask >> 3);
    let odd = product(1) << (mask >> 2 & 1);
    let sum = cpu.vector(op.v4).bits().wrapping_add(even).wrapping_add(odd);
    cpu.set_vector(op.v1, Vector::from_bits(sum));
    Ok(())
}

/// Divides each element. The first element that has no result causes a vector-processing
/// exception, or its result is zero.
///
/// - `a`, `b`: the dividends and the divisors.
/// - `ignores_exceptions`: true if the program does not want the exception.
/// - `operation`: calculates the quotient or the remainder.
#[inline(always)]
fn divide<E: Element>(
    a: Vector,
    b: Vector,
    ignores_exceptions: bool,
    operation: impl Fn(E, E) -> Option<E>,
) -> Result<Vector, Trap> {
    let mut result = Vector::default();
    for index in 0..E::COUNT {
        match operation(a.element(index), b.element(index)) {
            Some(value) => result = result.with_element(index, value),
            None if ignores_exceptions => {}
            None => return Err(vector_processing(index, INTEGER_DIVIDE)),
        }
    }
    Ok(result)
}

/// Makes a vector-processing exception.
///
/// - `index`: the number of the element.
/// - `reason`: the number of the exception.
fn vector_processing(index: usize, reason: u8) -> Trap {
    Trap { code: ProgramCode::VECTOR_PROCESSING, data: (index as u8) << 4 | reason }
}
