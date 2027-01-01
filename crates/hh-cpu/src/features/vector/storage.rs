// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c and zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions that copy between storage and the vector registers.

use super::{C, ENHANCEMENTS_1};
use crate::format::{Address, Register, RxeM, VectorRegister, VrsA, VrsB, VrsD, Vrv, Vrx, Vsi};
use crate::instruction_set::Opcode;
use crate::operand::Operand;
use crate::program::Trap;
use crate::space::Location;
use crate::vector::{Element, Vector, VectorInstaller, require, with_element};

/// The number of registers that one instruction can load or store.
const MAXIMUM_REGISTERS: usize = 16;

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    // One element.
    set.add(0xE700, "VLEB", load_element::<u8, false>);
    set.add(0xE701, "VLEH", load_element::<u16, false>);
    set.add(0xE702, "VLEG", load_element::<u64, false>);
    set.add(0xE703, "VLEF", load_element::<u32, false>);
    set.add(0xE704, "VLLEZ", |cpu: &mut C, op: Vrx| {
        let result = with_element!(cpu, size_of_single(cpu, op), [u8 u16 u32 u64], E => {
            single_element::<E, false>(cpu, op)?
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE705, "VLREP", |cpu: &mut C, op: Vrx| {
        let result = with_element!(cpu, op.m3.number(), [u8 u16 u32 u64], E => {
            Vector::splat(fetch_element::<E, false>(cpu, op)?)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE708, "VSTEB", store_element::<u8, false>);
    set.add(0xE709, "VSTEH", store_element::<u16, false>);
    set.add(0xE70A, "VSTEG", store_element::<u64, false>);
    set.add(0xE70B, "VSTEF", store_element::<u32, false>);

    // One element, with an index from a vector register.
    set.add(0xE712, "VGEG", |cpu: &mut C, op: Vrv| {
        let at = indexed_operand::<u64>(cpu, op)?;
        let value: u64 = cpu.fetch(at)?;
        cpu.set_vector(op.v1, cpu.vector(op.v1).with_element(op.m3.index(), value));
        Ok(())
    });
    set.add(0xE713, "VGEF", |cpu: &mut C, op: Vrv| {
        let at = indexed_operand::<u32>(cpu, op)?;
        let value: u32 = cpu.fetch(at)?;
        cpu.set_vector(op.v1, cpu.vector(op.v1).with_element(op.m3.index(), value));
        Ok(())
    });
    set.add(0xE71A, "VSCEG", |cpu: &mut C, op: Vrv| {
        let at = indexed_operand::<u64>(cpu, op)?;
        cpu.store(at, cpu.vector(op.v1).element::<u64>(op.m3.index()))
    });
    set.add(0xE71B, "VSCEF", |cpu: &mut C, op: Vrv| {
        let at = indexed_operand::<u32>(cpu, op)?;
        cpu.store(at, cpu.vector(op.v1).element::<u32>(op.m3.index()))
    });

    // One vector, or the left part of it.
    set.add(0xE706, "VL", |cpu: &mut C, op: Vrx| {
        let result = cpu.fetch_vector(cpu.operand(op.a2))?;
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE70E, "VST", |cpu: &mut C, op: Vrx| {
        cpu.store_vector(cpu.operand(op.a2), cpu.vector(op.v1))
    });
    set.add(0xE707, "VLBB", |cpu: &mut C, op: Vrx| {
        let length = length_to_boundary(cpu, op.a2, op.m3)?;
        load_left(cpu, op.v1, op.a2, length)
    });
    set.add(0xE737, "VLL", |cpu: &mut C, op: VrsB| {
        load_left(cpu, op.v1, op.a2, length_of_highest(cpu, op.r3))
    });
    set.add(0xE73F, "VSTL", |cpu: &mut C, op: VrsB| {
        let length = length_of_highest(cpu, op.r3);
        let bytes = cpu.vector(op.v1).bits().to_be_bytes();
        cpu.store_bytes(cpu.operand(op.a2), &bytes[..length])
    });

    // Up to 16 vectors.
    set.add(0xE736, "VLM", load_multiple);
    set.add(0xE73E, "VSTM", store_multiple);

    // This instruction does not use a vector register. Thus it is always permitted.
    set.0.add(Opcode::Six(0xE7, 0x27), "LCBB", load_count);
}

/// Adds the instructions of the vector packed-decimal facility. They load and store the right
/// part of a vector.
///
/// - `set`: receives the instructions.
pub fn install_rightmost(set: &mut VectorInstaller<'_>) {
    set.add(0xE635, "VLRL", |cpu: &mut C, op: Vsi| {
        require(op.i3 <= 15)?;
        load_right(cpu, op.v1, op.a2, usize::from(op.i3) + 1)
    });
    set.add(0xE637, "VLRLR", |cpu: &mut C, op: VrsD| {
        load_right(cpu, op.v1, op.a2, length_of_highest(cpu, op.r3))
    });
    set.add(0xE63D, "VSTRL", |cpu: &mut C, op: Vsi| {
        require(op.i3 <= 15)?;
        store_right(cpu, op.v1, op.a2, usize::from(op.i3) + 1)
    });
    set.add(0xE63F, "VSTRLR", |cpu: &mut C, op: VrsD| {
        store_right(cpu, op.v1, op.a2, length_of_highest(cpu, op.r3))
    });
}

/// Adds the instructions of the second vector-enhancements facility. They load and store
/// little-endian data.
///
/// - `set`: receives the instructions.
pub fn install_reversed(set: &mut VectorInstaller<'_>) {
    // The opposite order of the bytes in an element.
    set.add(0xE601, "VLEBRH", load_element::<u16, true>);
    set.add(0xE602, "VLEBRG", load_element::<u64, true>);
    set.add(0xE603, "VLEBRF", load_element::<u32, true>);
    set.add(0xE604, "VLLEBRZ", |cpu: &mut C, op: Vrx| {
        let result = with_element!(cpu, size_of_single(cpu, op), [u16 u32 u64], E => {
            single_element::<E, true>(cpu, op)?
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE605, "VLBRREP", |cpu: &mut C, op: Vrx| {
        let result = with_element!(cpu, op.m3.number(), [u16 u32 u64], E => {
            Vector::splat(fetch_element::<E, true>(cpu, op)?)
        });
        cpu.set_vector(op.v1, result);
        Ok(())
    });
    set.add(0xE609, "VSTEBRH", store_element::<u16, true>);
    set.add(0xE60A, "VSTEBRG", store_element::<u64, true>);
    set.add(0xE60B, "VSTEBRF", store_element::<u32, true>);

    /// Adds an instruction that loads a vector and then changes it, and the instruction that
    /// does the opposite.
    macro_rules! changed_vector {
        ($load:literal $load_name:literal, $store:literal $store_name:literal:
            [$($type:ident)*], $E:ident => $change:expr
        ) => {
            set.add($load, $load_name, |cpu: &mut C, op: Vrx| {
                let change = with_element!(cpu, op.m3.number(), [$($type)*], $E => $change);
                let source = cpu.fetch_vector(cpu.operand(op.a2))?;
                cpu.set_vector(op.v1, change(source));
                Ok(())
            });
            set.add($store, $store_name, |cpu: &mut C, op: Vrx| {
                let change = with_element!(cpu, op.m3.number(), [$($type)*], $E => $change);
                cpu.store_vector(cpu.operand(op.a2), change(cpu.vector(op.v1)))
            });
        };
    }
    changed_vector! {
        0xE606 "VLBR", 0xE60E "VSTBR": [u16 u32 u64 u128],
        E => (|vector| vector.map::<E>(Element::swap_bytes)) as fn(Vector) -> Vector
    }
    // The opposite order of the elements.
    changed_vector! {
        0xE607 "VLER", 0xE60F "VSTER": [u16 u32 u64],
        E => Vector::reverse::<E> as fn(Vector) -> Vector
    }
}

/// Reads an element from storage.
///
/// - `E`: the type of the element.
/// - `REVERSED`: true if the element is little-endian in storage.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn fetch_element<E: Element + Operand, const REVERSED: bool>(
    cpu: &mut C,
    op: Vrx,
) -> Result<E, Trap> {
    let value: E = cpu.fetch(cpu.operand(op.a2))?;
    Ok(if REVERSED { value.swap_bytes() } else { value })
}

/// `VLEB`, `VLEH`, `VLEF`, `VLEG`, `VLEBRH`, `VLEBRF`, `VLEBRG`: replaces one element with
/// an element from storage.
///
/// - `E`, `REVERSED`: see [`fetch_element`].
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The mask is the number of the element.
fn load_element<E: Element + Operand, const REVERSED: bool>(
    cpu: &mut C,
    op: Vrx,
) -> Result<(), Trap> {
    let index = op.m3.index();
    require(index < E::COUNT)?;
    let value = fetch_element::<E, REVERSED>(cpu, op)?;
    cpu.set_vector(op.v1, cpu.vector(op.v1).with_element(index, value));
    Ok(())
}

/// `VSTEB`, `VSTEH`, `VSTEF`, `VSTEG`, `VSTEBRH`, `VSTEBRF`, `VSTEBRG`: stores one element.
///
/// - `E`, `REVERSED`: see [`fetch_element`].
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The mask is the number of the element.
fn store_element<E: Element + Operand, const REVERSED: bool>(
    cpu: &mut C,
    op: Vrx,
) -> Result<(), Trap> {
    let index = op.m3.index();
    require(index < E::COUNT)?;
    let value: E = cpu.vector(op.v1).element(index);
    cpu.store(cpu.operand(op.a2), if REVERSED { value.swap_bytes() } else { value })
}

/// The mask of `VLLEZ` and `VLLEBRZ` that loads a word into element 0.
const LEFT_WORD: u8 = 6;

/// Returns the size code of the element for `VLLEZ` and `VLLEBRZ`.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn size_of_single(cpu: &C, op: Vrx) -> u8 {
    match op.m3.number() {
        LEFT_WORD if cpu.instructions().has_facility(ENHANCEMENTS_1) => u32::SIZE_CODE,
        size => size,
    }
}

/// Makes a vector with one element from storage. The other elements are zero.
///
/// - `E`, `REVERSED`: see [`fetch_element`].
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn single_element<E: Element + Operand, const REVERSED: bool>(
    cpu: &mut C,
    op: Vrx,
) -> Result<Vector, Trap> {
    // Usually the place is the last element of the left half.
    let index = if op.m3.number() == LEFT_WORD { 0 } else { E::COUNT / 2 - 1 };
    Ok(Vector::default().with_element(index, fetch_element::<E, REVERSED>(cpu, op)?))
}

/// Returns the place of a storage operand for which the index is in a vector register.
///
/// - `E`: the type of the index.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn indexed_operand<E: Element>(cpu: &C, op: Vrv) -> Result<Location, Trap> {
    let element = op.m3.index();
    require(element < E::COUNT)?;
    let index = cpu.vector(op.v2).element::<E>(element).zero_extend() as u64;
    Ok(cpu.after(cpu.operand(op.a2), index))
}

/// Returns the number of bytes, 1 to 16, from a register that contains the number of the last
/// byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
fn length_of_highest(cpu: &C, register: Register) -> usize {
    cpu.register::<u32>(register).min(15) as usize + 1
}

/// Returns the number of bytes from an address to a boundary, but not more than 16.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the address.
/// - `size`: the distance between boundaries. Zero is 64 bytes, one is 128 bytes, and so on.
#[inline(always)]
fn length_to_boundary(cpu: &C, address: Address, size: Register) -> Result<usize, Trap> {
    require(size.number() <= 6)?;
    let boundary = 64 << size.number();
    Ok((boundary - cpu.address(address) % boundary).min(16) as usize)
}

/// Loads the left bytes of a vector register. The other bytes become zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `address`: the address of the first byte.
/// - `length`: the number of bytes, 1 to 16.
fn load_left(
    cpu: &mut C,
    register: VectorRegister,
    address: Address,
    length: usize,
) -> Result<(), Trap> {
    let mut bytes = [0; 16];
    cpu.fetch_bytes(cpu.operand(address), &mut bytes[..length])?;
    cpu.set_vector(register, Vector::from_bits(u128::from_be_bytes(bytes)));
    Ok(())
}

/// Loads the right bytes of a vector register. The other bytes become zero.
///
/// - `cpu`, `register`, `address`, `length`: see [`load_left`].
fn load_right(
    cpu: &mut C,
    register: VectorRegister,
    address: Address,
    length: usize,
) -> Result<(), Trap> {
    let mut bytes = [0; 16];
    cpu.fetch_bytes(cpu.operand(address), &mut bytes[16 - length..])?;
    cpu.set_vector(register, Vector::from_bits(u128::from_be_bytes(bytes)));
    Ok(())
}

/// Stores the right bytes of a vector register.
///
/// - `cpu`, `register`, `address`, `length`: see [`load_left`].
fn store_right(
    cpu: &mut C,
    register: VectorRegister,
    address: Address,
    length: usize,
) -> Result<(), Trap> {
    let bytes = cpu.vector(register).bits().to_be_bytes();
    cpu.store_bytes(cpu.operand(address), &bytes[16 - length..])
}

/// `LCBB`: puts the number of bytes that `VLBB` loads into a general register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_count(cpu: &mut C, op: RxeM) -> Result<(), Trap> {
    let length = length_to_boundary(cpu, op.a2, op.m3)?;
    cpu.set_register(op.r1, length as u32);
    cpu.psw.condition = if length == 16 { 0 } else { 3 };
    Ok(())
}

/// Returns the numbers of the registers of `VLM` or `VSTM`.
///
/// - `op`: the operands. The third operand is the last register.
#[inline(always)]
fn register_range(op: VrsA) -> Result<std::ops::RangeInclusive<usize>, Trap> {
    let (first, last) = (op.v1.index(), op.v3.index());
    require(first <= last && last - first < MAXIMUM_REGISTERS)?;
    Ok(first..=last)
}

/// `VLM`: loads up to 16 vector registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The third operand is the last register.
fn load_multiple(cpu: &mut C, op: VrsA) -> Result<(), Trap> {
    let registers = register_range(op)?;
    let mut bytes = [[0; 16]; MAXIMUM_REGISTERS];
    let used = &mut bytes[..registers.clone().count()];
    cpu.fetch_bytes(cpu.operand(op.a2), used.as_flattened_mut())?;
    for (register, &bytes) in cpu.vector[registers].iter_mut().zip(&*used) {
        *register = Vector::from_bits(u128::from_be_bytes(bytes));
    }
    Ok(())
}

/// `VSTM`: stores up to 16 vector registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The third operand is the last register.
fn store_multiple(cpu: &mut C, op: VrsA) -> Result<(), Trap> {
    let registers = register_range(op)?;
    let mut bytes = [[0; 16]; MAXIMUM_REGISTERS];
    let used = &mut bytes[..registers.clone().count()];
    for (bytes, register) in used.iter_mut().zip(&cpu.vector[registers]) {
        *bytes = register.bits().to_be_bytes();
    }
    cpu.store_bytes(cpu.operand(op.a2), used.as_flattened())
}
