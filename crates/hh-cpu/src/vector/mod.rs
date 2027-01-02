// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The vector registers, and operations on all elements of a vector.
//!
//! A vector has 128 bits. An instruction divides it into 16 bytes, 8 halfwords, 4 words,
//! 2 doublewords or 1 quadword. Element 0 is on the left.

mod element;
mod host;

pub use element::{Element, Narrow};
pub use host::carryless_multiply;

use crate::arch::{Arch, Cr0, ZArch};
use crate::cpu::Cpu;
use crate::format::{Format, VectorRegister};
use crate::instruction_set::{Handler, Installer, Opcode};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// A value of 128 bits. The bytes are in the order that the host uses for an integer.
///
/// An `u128` is not applicable here, because the compiler keeps it in two general registers
/// of the host, and then does not make vector instructions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct Vector([u8; 16]);

impl Vector {
    /// Makes a vector from an integer. Element 0 is in the high bits.
    ///
    /// - `bits`: the integer.
    #[inline(always)]
    pub const fn from_bits(bits: u128) -> Self {
        Self(bits.to_ne_bytes())
    }

    /// Returns the vector as an integer. Element 0 is in the high bits.
    #[inline(always)]
    pub const fn bits(self) -> u128 {
        u128::from_ne_bytes(self.0)
    }

    /// Returns the place of an element in [`Element::Lanes`].
    ///
    /// - `index`: the number of the element. The function uses only its low bits.
    #[inline(always)]
    const fn lane<E: Element>(index: usize) -> usize {
        let index = index % E::COUNT;
        if cfg!(target_endian = "little") { E::COUNT - 1 - index } else { index }
    }

    /// Returns one element.
    ///
    /// - `index`: the number of the element. The function uses only its low bits.
    #[inline(always)]
    pub fn element<E: Element>(self, index: usize) -> E {
        E::split(self).as_ref()[Self::lane::<E>(index)]
    }

    /// Returns the vector with one different element.
    ///
    /// - `index`: the number of the element. The function uses only its low bits.
    /// - `value`: the new element.
    #[inline(always)]
    pub fn with_element<E: Element>(self, index: usize, value: E) -> Self {
        let mut lanes = E::split(self);
        lanes.as_mut()[Self::lane::<E>(index)] = value;
        E::join(lanes)
    }

    /// Makes a vector in which all elements are equal.
    ///
    /// - `value`: the element.
    #[inline(always)]
    pub fn splat<E: Element>(value: E) -> Self {
        Self::default().map(|_: E| value)
    }

    /// Makes a vector from the number of each element.
    ///
    /// - `element`: returns the element with this number.
    #[inline(always)]
    pub fn from_fn<E: Element>(element: impl Fn(usize) -> E) -> Self {
        let mut lanes = E::split(Self::default());
        for index in 0..E::COUNT {
            lanes.as_mut()[Self::lane::<E>(index)] = element(index);
        }
        E::join(lanes)
    }

    /// Calculates each element of a vector from one element.
    ///
    /// - `operation`: the calculation.
    #[inline(always)]
    pub fn map<E: Element>(self, operation: impl Fn(E) -> E) -> Self {
        let mut lanes = E::split(self);
        for lane in lanes.as_mut() {
            *lane = operation(*lane);
        }
        E::join(lanes)
    }

    /// Calculates each element of a vector from the elements of two vectors.
    ///
    /// - `b`: the second vector.
    /// - `operation`: the calculation.
    #[inline(always)]
    pub fn zip<E: Element>(self, b: Self, operation: impl Fn(E, E) -> E) -> Self {
        let (mut lanes, b) = (E::split(self), E::split(b));
        for (lane, &b) in lanes.as_mut().iter_mut().zip(b.as_ref()) {
            *lane = operation(*lane, b);
        }
        E::join(lanes)
    }

    /// Calculates each element of a vector from the elements of three vectors.
    ///
    /// - `b`, `c`: the second and the third vector.
    /// - `operation`: the calculation.
    #[inline(always)]
    pub fn zip3<E: Element>(self, b: Self, c: Self, operation: impl Fn(E, E, E) -> E) -> Self {
        let (mut lanes, b, c) = (E::split(self), E::split(b), E::split(c));
        for ((lane, &b), &c) in lanes.as_mut().iter_mut().zip(b.as_ref()).zip(c.as_ref()) {
            *lane = operation(*lane, b, c);
        }
        E::join(lanes)
    }

    /// Returns the elements in the opposite order.
    #[inline(always)]
    pub fn reverse<E: Element>(self) -> Self {
        let mut lanes = E::split(self);
        lanes.as_mut().reverse();
        E::join(lanes)
    }

    /// Changes the elements of two vectors into elements of half the size.
    ///
    /// - `low`: the vector for the right half of the result. This vector is the left half.
    /// - `operation`: changes one element.
    #[inline(always)]
    pub fn pack<E: Narrow>(self, low: Self, operation: impl Fn(E::Wide) -> E) -> Self {
        // The first lane is the element on the right if the host is little-endian.
        let halves = if cfg!(target_endian = "little") { [low, self] } else { [self, low] };
        let mut lanes = E::split(Self::default());
        for (lanes, half) in lanes.as_mut().chunks_exact_mut(E::Wide::COUNT).zip(halves) {
            for (lane, &wide) in lanes.iter_mut().zip(E::Wide::split(half).as_ref()) {
                *lane = operation(wide);
            }
        }
        E::join(lanes)
    }

    /// Changes half of the elements into elements of double size. The type tells if the
    /// numbers have a sign.
    ///
    /// - `LOW`: true for the right half, and false for the left half.
    #[inline(always)]
    pub fn unpack<E: Narrow, const LOW: bool>(self) -> Self {
        let narrow = E::split(self);
        let start = if LOW == cfg!(target_endian = "little") { 0 } else { E::COUNT / 2 };
        let mut lanes = E::Wide::split(Self::default());
        for (lane, &element) in lanes.as_mut().iter_mut().zip(&narrow.as_ref()[start..]) {
            *lane = element.to_wide();
        }
        E::Wide::join(lanes)
    }

    /// Returns the number of the first byte that is not zero, or 16.
    #[inline(always)]
    pub const fn first_byte_with_ones(self) -> u32 {
        self.bits().leading_zeros() / 8
    }
}

impl Vector {
    /// Selects each byte of the result from the 32 bytes of two vectors.
    ///
    /// - `low`: the vector with the bytes 16 to 31. This vector has the bytes 0 to 15.
    /// - `selection`: the numbers of the bytes. The function uses the low five bits.
    #[inline]
    pub fn permute(self, low: Self, selection: Self) -> Self {
        let bytes = [self, low].map(|vector| vector.bits().to_be_bytes());
        let bytes = bytes.as_flattened();
        selection.map(|number: u8| bytes[usize::from(number & 31)])
    }
}

impl<A: Arch> Cpu<A> {
    /// Reads a vector register.
    ///
    /// - `register`: the register.
    #[inline(always)]
    pub fn vector(&self, register: VectorRegister) -> Vector {
        self.vector[register.index()]
    }

    /// Writes a vector register. The left half of the registers 0 to 15 is also a
    /// floating-point register.
    ///
    /// - `register`: the register.
    /// - `value`: the new value.
    #[inline(always)]
    pub fn set_vector(&mut self, register: VectorRegister, value: Vector) {
        self.vector[register.index()] = value;
    }

    /// Examines that the program is permitted to use vector instructions.
    #[inline(always)]
    pub fn require_vector(&self) -> Result<(), Trap> {
        const PERMITTED: u64 = Cr0::VECTOR | Cr0::ALL_FLOAT_REGISTERS;
        let control = self.control[0] & self.permitted_controls;
        if control & PERMITTED == PERMITTED { Ok(()) } else { Err(Trap::VECTOR) }
    }

    /// Reads 16 bytes from storage.
    ///
    /// - `at`: the place of the first byte.
    #[inline]
    pub fn fetch_vector(&mut self, at: Location) -> Result<Vector, Trap> {
        let mut bytes = [0; 16];
        self.fetch_array(at, &mut bytes)?;
        Ok(Vector::from_bits(u128::from_be_bytes(bytes)))
    }

    /// Writes 16 bytes to storage. If it causes an exception, it writes nothing.
    ///
    /// - `at`: the place of the first byte.
    /// - `value`: the bytes.
    #[inline]
    pub fn store_vector(&mut self, at: Location, value: Vector) -> Result<(), Trap> {
        self.store_array(at, &value.bits().to_be_bytes())
    }
}

/// Adds vector instructions to the instruction set. Each of them first examines that the
/// program is permitted to use vector instructions.
pub struct VectorInstaller<'a>(pub &'a mut Installer<ZArch>);

impl VectorInstaller<'_> {
    /// Adds one instruction.
    ///
    /// - `code`: bytes 0 and 5 of the instruction. For example, `0xE7F3` is `VA`.
    /// - `mnemonic`: the name in the assembler language.
    /// - `handler`: the function that executes the instruction.
    pub fn add<F: Format>(
        &mut self,
        code: u16,
        mnemonic: &'static str,
        handler: impl Handler<ZArch, F>,
    ) {
        let [first, last] = code.to_be_bytes();
        self.0.add(Opcode::Six(first, last), mnemonic, move |cpu: &mut Cpu<ZArch>, op: F| {
            cpu.require_vector()?;
            handler(cpu, op)
        });
    }
}

/// Returns a specification exception if a condition is false.
///
/// - `condition`: the condition.
#[inline(always)]
pub fn require(condition: bool) -> Result<(), Trap> {
    if condition { Ok(()) } else { Err(ProgramCode::SPECIFICATION.into()) }
}

/// Selects the type of the elements from a mask, and calculates an expression. A different
/// mask causes a specification exception.
///
/// - `$cpu`: the CPU that executes the instruction.
/// - `$size`: the mask, as a number.
/// - `$type`: the types that the mask can select.
/// - `$facility`, `$other`: more types, which need a facility.
/// - `$element`: the name of the type in the expression.
/// - `$body`: the expression.
macro_rules! with_element {
    (
        $cpu:expr, $size:expr, [$($type:ident)* $(; $facility:literal: $($other:ident)+)?],
        $element:ident => $body:expr
    ) => {
        match $size {
            $(<$type as $crate::vector::Element>::SIZE_CODE => {
                type $element = $type;
                $body
            })*
            $($(<$other as $crate::vector::Element>::SIZE_CODE
                if $cpu.instructions().has_facility($facility) =>
            {
                type $element = $other;
                $body
            })+)?
            _ => return Err($crate::program::ProgramCode::SPECIFICATION.into()),
        }
    };
}

pub(crate) use with_element;

#[cfg(test)]
mod tests {
    use super::*;

    /// A vector in which each byte is different.
    const BYTES: Vector = Vector::from_bits(0x0001_0203_0405_0607_0809_0A0B_0C0D_0E0F);

    #[test]
    fn element_zero_is_on_the_left() {
        assert_eq!(BYTES.element::<u8>(1), 1);
        assert_eq!(BYTES.element::<u16>(7), 0x0E0F);
        assert_eq!(BYTES.element::<u32>(0), 0x0001_0203);
        assert_eq!(BYTES.with_element(1, 0_u64).bits(), 0x0001_0203_0405_0607 << 64);
        assert_eq!(Vector::from_fn(|index| index as u8), BYTES);
        assert_eq!(Vector::splat(0x12_u8).bits(), 0x1212_1212_1212_1212_1212_1212_1212_1212);
    }

    #[test]
    fn pack_and_unpack_keep_the_order() {
        let [high, low] = [BYTES.unpack::<u8, false>(), BYTES.unpack::<u8, true>()];
        assert_eq!(high.bits(), 0x0000_0001_0002_0003_0004_0005_0006_0007);
        assert_eq!(low.bits(), 0x0008_0009_000A_000B_000C_000D_000E_000F);
        assert_eq!(high.pack(low, u8::from_wide), BYTES);
        let negative = Vector::splat(-2_i32).unpack::<i32, true>();
        assert_eq!(negative, Vector::splat(-2_i64));
    }

    #[test]
    fn the_first_byte_with_ones() {
        assert_eq!(Vector::default().first_byte_with_ones(), 16);
        assert_eq!(Vector::from_bits(1).first_byte_with_ones(), 15);
        assert_eq!(BYTES.first_byte_with_ones(), 1);
    }
}
