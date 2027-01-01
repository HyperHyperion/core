// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions that copy, generate and change the places of elements.

use super::{C, Double};
use crate::format::{VriA, VriB, VriC, VriK, VrrA, VrrB, VrrC, VrrD, VrrE, VrrF, VrsB, VrsC};
use crate::operand::Operand;
use crate::program::Trap;
use crate::vector::{Element, Narrow, Vector, VectorInstaller, require, with_element};

/// Adds instructions that do a logical operation on all bits of two vectors.
///
/// - `$set`: receives the instructions.
macro_rules! bitwise {
    ($set:ident: $($code:literal $mnemonic:literal |$a:ident, $b:ident| $result:expr;)*) => {$(
        $set.add($code, $mnemonic, |cpu: &mut C, op: VrrC| {
            let result = cpu.vector(op.v2).zip::<u64>(cpu.vector(op.v3), |$a, $b| $result);
            cpu.set_vector(op.v1, result);
            Ok(())
        });
    )*};
}

/// Adds instructions that change half of the elements into elements of double size.
///
/// - `$set`: receives the instructions.
/// - `$low`: true for the right half of the vector.
/// - `$types`: the types of the source elements.
macro_rules! unpack {
    ($set:ident: $($code:literal $mnemonic:literal $low:literal [$($types:tt)*];)*) => {$(
        $set.add($code, $mnemonic, |cpu: &mut C, op: VrrA| {
            let source = cpu.vector(op.v2);
            let result = with_element!(cpu, op.m3.number(), [$($types)*], E => {
                source.unpack::<E, $low>()
            });
            cpu.set_vector(op.v1, result);
            Ok(())
        });
    )*};
}

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    // General registers.
    set.add(0xE721, "VLGV", element_to_register);
    set.add(0xE722, "VLVG", register_to_element);
    set.add(0xE762, "VLVGP", registers_to_vector);

    // Immediate operands.
    set.add(0xE740, "VLEIB", load_element_immediate::<u8>);
    set.add(0xE741, "VLEIH", load_element_immediate::<u16>);
    set.add(0xE742, "VLEIG", load_element_immediate::<u64>);
    set.add(0xE743, "VLEIF", load_element_immediate::<u32>);
    set.add(0xE744, "VGBM", |cpu: &mut C, op: VriA| {
        cpu.set_vector(op.v1, element_masks::<u8>(u32::from(op.i2 as u16) << 16));
        Ok(())
    });
    set.add(0xE745, "VREPI", |cpu: &mut C, op: VriA| {
        let result = with_element!(cpu, op.m3.number(), [u8 u16 u32 u64], E => {
            Vector::splat::<E>(Operand::from_bits(i64::from(op.i2) as u64))
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE746, "VGM", |cpu: &mut C, op: VriB| {
        let result = with_element!(cpu, op.m4.number(), [u8 u16 u32 u64], E => {
            Vector::splat(bit_range::<E>(op.i2, op.i3))
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE74D, "VREP", |cpu: &mut C, op: VriC| {
        let index = usize::from(op.i2);
        let source = cpu.vector(op.v3);
        let result = with_element!(cpu, op.m4.number(), [u8 u16 u32 u64], E => {
            require(index < E::COUNT)?;
            Vector::splat::<E>(source.element(index))
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });

    // Complete vectors.
    set.add(0xE756, "VLR", |cpu: &mut C, op: VrrA| {
        cpu.set_vector(op.v1, cpu.vector(op.v2));
        Ok(())
    });
    bitwise! { set:
        0xE768 "VN" |a, b| a & b;
        0xE769 "VNC" |a, b| a & !b;
        0xE76A "VO" |a, b| a | b;
        0xE76B "VNO" |a, b| !(a | b);
        0xE76D "VX" |a, b| a ^ b;
    }
    set.add(0xE78D, "VSEL", |cpu: &mut C, op: VrrE| {
        let [a, b, mask] = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register));
        cpu.set_vector(op.v1, a.zip3::<u64>(b, mask, |a, b, mask| a & mask | b & !mask));
        Ok(())
    });

    // The places of elements.
    set.add(0xE75F, "VSEG", |cpu: &mut C, op: VrrA| {
        let source = cpu.vector(op.v2);
        let result = with_element!(cpu, op.m3.number(), [u8 u16 u32], E => {
            let unused = i64::BITS - E::BITS;
            source.map::<i64>(|element| element << unused >> unused)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE760, "VMRL", merge::<true>);
    set.add(0xE761, "VMRH", merge::<false>);
    unpack! { set:
        0xE7D4 "VUPLL" true [u8 u16 u32; 198: u64];
        0xE7D5 "VUPLH" false [u8 u16 u32; 198: u64];
        0xE7D6 "VUPL" true [i8 i16 i32; 198: i64];
        0xE7D7 "VUPH" false [i8 i16 i32; 198: i64];
    }
    set.add(0xE784, "VPDI", |cpu: &mut C, op: VrrC| {
        let selection = usize::from(op.m4.number());
        let high = cpu.vector(op.v2).element::<u64>(selection >> 2);
        let low = cpu.vector(op.v3).element::<u64>(selection);
        cpu.set_vector(op.v1, Vector::splat(low).with_element(0, high));
        Ok(())
    });
    set.add(0xE78C, "VPERM", permute);

    // Elements of half the size. The code in the instruction is for the size of the sources.
    set.add(0xE794, "VPK", |cpu: &mut C, op: VrrC| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let result = with_element!(cpu, op.m4.number().wrapping_sub(1), [u8 u16 u32], E => {
            a.pack(b, E::from_wide)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE795, "VPKLS", |cpu: &mut C, op: VrrB| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let [result, changed] =
            with_element!(cpu, op.m4.number().wrapping_sub(1), [u8 u16 u32], E => {
                pack_saturated(a, b, E::MIN, E::MAX)
            });
        finish_pack(cpu, op, result, changed);
        Ok(())
    });
    set.add(0xE797, "VPKS", |cpu: &mut C, op: VrrB| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let [result, changed] =
            with_element!(cpu, op.m4.number().wrapping_sub(1), [i8 i16 i32], E => {
                pack_saturated(a, b, E::MIN, E::MAX)
            });
        finish_pack(cpu, op, result, changed);
        Ok(())
    });
}

/// Adds the instructions of the first vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_1(set: &mut VectorInstaller<'_>) {
    bitwise! { set:
        0xE76C "VNX" |a, b| !(a ^ b);
        0xE76E "VNN" |a, b| !(a & b);
        0xE76F "VOC" |a, b| a | !b;
    }
    set.add(0xE785, "VBPERM", permute_bits);
}

/// Adds the instructions of the third vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_3(set: &mut VectorInstaller<'_>) {
    set.add(0xE754, "VGEM", |cpu: &mut C, op: VrrA| {
        let bits = cpu.vector(op.v2).element(0);
        let result = with_element!(cpu, op.m3.number(), [u8 u16 u32 u64 u128], E => {
            element_masks::<E>(bits)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE788, "VEVAL", evaluate);
    set.add(0xE789, "VBLEND", |cpu: &mut C, op: VrrD| {
        let [a, b, c] = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register));
        let result = with_element!(cpu, op.m5.number(), [i8 i16 i32 i64 i128], E => {
            a.zip3::<E>(b, c, |a, b, c| if c < 0 { a } else { b })
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
}

/// `VLGV`: copies an element into a general register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The address is the number of the element.
fn element_to_register(cpu: &mut C, op: VrsC) -> Result<(), Trap> {
    let index = cpu.address(op.a2) as usize;
    let source = cpu.vector(op.v3);
    let value = with_element!(cpu, op.m4.number(), [u8 u16 u32 u64], E => {
        source.element::<E>(index).zero_extend() as u64
    });
    cpu.set_register(op.r1, value);
    Ok(())
}

/// `VLVG`: copies the right part of a general register into an element.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The address is the number of the element.
fn register_to_element(cpu: &mut C, op: VrsB) -> Result<(), Trap> {
    let index = cpu.address(op.a2) as usize;
    let target = cpu.vector(op.v1);
    let result = with_element!(cpu, op.m4.number(), [u8 u16 u32 u64], E => {
        target.with_element::<E>(index, cpu.register(op.r3))
    });
    cpu.set_vector(op.v1, result);
    Ok(())
}

/// `VLVGP`: copies two general registers into the halves of a vector.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn registers_to_vector(cpu: &mut C, op: VrrF) -> Result<(), Trap> {
    let [high, low] = [op.r2, op.r3].map(|register| cpu.register::<u64>(register));
    cpu.set_vector(op.v1, Vector::splat(low).with_element(0, high));
    Ok(())
}

/// `VLEIB`, `VLEIH`, `VLEIF`, `VLEIG`: replaces an element with a signed number from the
/// instruction.
///
/// - `E`: the type of the element.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The mask is the number of the element.
fn load_element_immediate<E: Element + Operand>(cpu: &mut C, op: VriA) -> Result<(), Trap> {
    let index = op.m3.index();
    require(index < E::COUNT)?;
    let value = E::from_bits(i64::from(op.i2) as u64);
    cpu.set_vector(op.v1, cpu.vector(op.v1).with_element(index, value));
    Ok(())
}

/// Makes a vector in which each element has only ones or only zeros.
///
/// - `E`: the type of the elements.
/// - `bits`: one bit for each element. The high bit is for element 0.
#[inline(always)]
fn element_masks<E: Element>(bits: u32) -> Vector {
    Vector::from_fn(|index| E::mask(bits >> (31 - index) & 1 != 0))
}

/// Makes an element in which a range of bits are ones. If the last bit is before the first
/// bit, the range continues from the right end to the left end.
///
/// - `E`: the type of the element.
/// - `first`, `last`: the numbers of the bits. Bit 0 is on the left. The function uses only
///   the low bits of these numbers.
fn bit_range<E: Element>(first: u8, last: u8) -> E {
    let [first, last] = [first, last].map(|bit| u32::from(bit) % E::BITS);
    let from_first = E::ONES >> first;
    let to_last = E::ONES << (E::BITS - 1 - last);
    if first <= last { from_first & to_last } else { from_first | to_last }
}

/// `VMRL`, `VMRH`: takes the elements from a half of two vectors in turn.
///
/// - `LOW`: true for the right half.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn merge<const LOW: bool>(cpu: &mut C, op: VrrC) -> Result<(), Trap> {
    let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    let result = with_element!(cpu, op.m4.number(), [u8 u16 u32 u64], E => {
        let [a, b] = [a, b].map(|source| source.unpack::<E, LOW>());
        a.zip::<Double<E>>(b, |even, odd| even << E::BITS | odd)
    });
    cpu.set_vector(op.v1, result);
    Ok(())
}

/// Changes the elements of two vectors into elements of half the size. A number that does
/// not fit becomes the smallest or the largest number. The function returns the result, and
/// a vector that has ones in the place of each number that did not fit.
///
/// - `E`: the type of the results.
/// - `a`, `b`: the vectors.
/// - `smallest`, `largest`: the limits.
#[inline(always)]
fn pack_saturated<E: Narrow>(a: Vector, b: Vector, smallest: E, largest: E) -> [Vector; 2] {
    let limits = [smallest.to_wide(), largest.to_wide()];
    [
        a.pack(b, |number: E::Wide| E::from_wide(number.clamp(limits[0], limits[1]))),
        a.pack(b, |number: E::Wide| E::mask(number < limits[0] || number > limits[1])),
    ]
}

/// Writes the result of `VPKLS` or `VPKS`, and sets the condition code if the program
/// requests it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `result`, `changed`: the vectors from [`pack_saturated`].
#[inline(always)]
fn finish_pack(cpu: &mut C, op: VrrB, result: Vector, changed: Vector) {
    cpu.set_vector(op.v1, result);
    if op.m5.number() & 1 != 0 {
        cpu.psw.condition = match changed.bits() {
            0 => 0,
            u128::MAX => 3,
            _ => 1,
        };
    }
}

/// `VPERM`: selects each byte of the result from the 32 bytes of two vectors.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each byte of the fourth operand is the number of a source byte.
fn permute(cpu: &mut C, op: VrrE) -> Result<(), Trap> {
    let [a, b, selection] = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register));
    cpu.set_vector(op.v1, a.permute(b, selection));
    Ok(())
}

/// `VBPERM`: selects 16 bits from a vector. A bit number that is larger than 127 selects a
/// zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each byte of the third operand is the number of a bit.
fn permute_bits(cpu: &mut C, op: VrrC) -> Result<(), Trap> {
    let source = cpu.vector(op.v2).bits();
    let bits = cpu.vector(op.v3).bits().to_be_bytes().into_iter().fold(0, |bits, number| {
        let bit = (source << (number & 127) >> 127) as u64 & u64::from(number < 128);
        bits << 1 | bit
    });
    cpu.set_vector(op.v1, Vector::default().with_element(0, bits));
    Ok(())
}

/// `VEVAL`: calculates any logical function of three vectors.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The immediate byte is the truth table. Its high bit is the result
///   for three zeros, and its low bit is the result for three ones.
fn evaluate(cpu: &mut C, op: VriK) -> Result<(), Trap> {
    let sources = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register).bits());
    let result = (0..8).filter(|row| op.i5 << row & 0x80 != 0).fold(0, |result, row| {
        let rows = [row >> 2, row >> 1, row].map(|bit| bit & 1 != 0);
        let matches = sources.iter().zip(rows).fold(u128::MAX, |matches, (&source, is_one)| {
            matches & if is_one { source } else { !source }
        });
        result | matches
    });
    cpu.set_vector(op.v1, Vector::from_bits(result));
    Ok(())
}
