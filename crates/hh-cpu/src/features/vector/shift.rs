// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Shifts of a complete vector, and of a pair of vectors.

use super::C;
use crate::format::{VriD, VrrC};
use crate::program::Trap;
use crate::vector::{Vector, VectorInstaller, require, with_element};

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    /// Adds an instruction that moves bits, and the instruction that moves bytes in the same
    /// direction.
    macro_rules! shift {
        ($($bits:literal $bits_name:literal, $bytes:literal $bytes_name:literal:
            |$a:ident, $count:ident| $result:expr;)*
        ) => {$(
            set.add($bits, $bits_name, |cpu: &mut C, op: VrrC| {
                shift_by_bits(cpu, op, |$a, $count| $result)
            });
            set.add($bytes, $bytes_name, |cpu: &mut C, op: VrrC| {
                shift_by_bytes(cpu, op, |$a, $count| $result)
            });
        )*};
    }
    shift! {
        0xE774 "VSL", 0xE775 "VSLB": |a, count| a << count;
        0xE77C "VSRL", 0xE77D "VSRLB": |a, count| a >> count;
        0xE77E "VSRA", 0xE77F "VSRAB": |a, count| (a as i128 >> count) as u128;
    }
    set.add(0xE777, "VSLDB", |cpu: &mut C, op: VriD| {
        shift_pair(cpu, op, 8 * u32::from(op.i4 & 15));
        Ok(())
    });
    set.add(0xE772, "VERIM", |cpu: &mut C, op: VriD| {
        let [target, source, mask] = [op.v1, op.v2, op.v3].map(|register| cpu.vector(register));
        let result = with_element!(cpu, op.m5.number(), [u8 u16 u32 u64], E => {
            let count = u32::from(op.i4) % E::BITS;
            target.zip3::<E>(source, mask, |target, source, mask| {
                source.rotate_left(count) & mask | target & !mask
            })
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
}

/// Adds the instructions of the second vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_2(set: &mut VectorInstaller<'_>) {
    set.add(0xE786, "VSLD", |cpu: &mut C, op: VriD| {
        require(op.i4 < 8)?;
        shift_pair(cpu, op, op.i4.into());
        Ok(())
    });
    set.add(0xE787, "VSRD", |cpu: &mut C, op: VriD| {
        require(op.i4 < 8)?;
        shift_pair(cpu, op, 128 - u32::from(op.i4));
        Ok(())
    });
}

/// `VSL`, `VSRL`, `VSRA`: moves a vector by 0 to 7 bits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low bits of each byte of the third operand are the number of
///   bits for the same byte of the result. Usually all of them are equal.
/// - `shift`: moves the bits.
#[inline(always)]
fn shift_by_bits(cpu: &mut C, op: VrrC, shift: impl Fn(u128, u32) -> u128) -> Result<(), Trap> {
    let source = cpu.vector(op.v2).bits();
    let counts = cpu.vector(op.v3).map::<u8>(|count| count & 7);
    let count: u8 = counts.element(0);
    let result = if counts == Vector::splat(count) {
        Vector::from_bits(shift(source, count.into()))
    } else {
        Vector::from_fn(|index| {
            let count: u8 = counts.element(index);
            Vector::from_bits(shift(source, count.into())).element::<u8>(index)
        })
    };
    cpu.set_vector(op.v1, result);
    Ok(())
}

/// `VSLB`, `VSRLB`, `VSRAB`: moves a vector by 0 to 15 bytes.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Bits 1 to 4 of byte 7 of the third operand are the number of bytes.
/// - `shift`: moves the bits.
#[inline(always)]
fn shift_by_bytes(cpu: &mut C, op: VrrC, shift: impl Fn(u128, u32) -> u128) -> Result<(), Trap> {
    let count = cpu.vector(op.v3).element::<u8>(7) & 0x78;
    cpu.set_vector(op.v1, Vector::from_bits(shift(cpu.vector(op.v2).bits(), count.into())));
    Ok(())
}

/// Writes 128 bits that start in the second operand and continue in the third operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `start`: the number of the first bit, 0 to 128.
#[inline(always)]
fn shift_pair(cpu: &mut C, op: VriD, start: u32) {
    let [high, low] = [cpu.vector(op.v2).bits(), cpu.vector(op.v3).bits()];
    let result = match start {
        0 => high,
        128 => low,
        _ => high << start | low >> (128 - start),
    };
    cpu.set_vector(op.v1, Vector::from_bits(result));
}
