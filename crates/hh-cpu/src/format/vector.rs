// SPDX-License-Identifier: QPL-1.0
// INSTFMTS.H   (C) Copyright Jan Jaeger, 2000-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from instfmts.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The formats of the vector instructions.

use super::{Address, Format, Instruction, Register};

/// The number of a vector register, 0 to 31.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorRegister(u8);

impl VectorRegister {
    /// Makes a register number from the low five bits of a number.
    ///
    /// - `number`: the number.
    #[inline(always)]
    pub const fn new(number: u8) -> Self {
        Self(number & 31)
    }

    /// Returns the number.
    #[inline(always)]
    pub const fn number(self) -> u8 {
        self.0 & 31
    }

    /// Returns the number as an array index. It is always less than 32.
    #[inline(always)]
    pub const fn index(self) -> usize {
        self.number() as usize
    }
}

impl Instruction {
    /// Returns a vector register. A field has the low four bits of the number. The high bit
    /// is in byte 4.
    ///
    /// - `field`: the number of the field, from left to right. The fields 0 to 2 are the
    ///   first three groups of four bits after byte 0, and field 3 is the high half of
    ///   byte 4.
    #[inline(always)]
    const fn vector(self, field: u32) -> VectorRegister {
        let low = match field {
            0 => self.high(1),
            1 => self.low(1),
            2 => self.high(2),
            _ => self.high(4),
        };
        let high = self.byte(4) >> (3 - field) & 1;
        VectorRegister::new(high << 4 | low.number())
    }

    /// Returns a vector register from the high half of byte 4. Its high bit is the last bit of this
    /// byte.
    #[inline(always)]
    const fn last_vector(self) -> VectorRegister {
        VectorRegister::new((self.byte(4) & 1) << 4 | self.high(4).number())
    }

    /// Returns the immediate byte that is in two halves: the low half of byte 3, and the high
    /// half of byte 4.
    #[inline(always)]
    const fn middle_byte(self) -> u8 {
        self.low(3).number() << 4 | self.high(4).number()
    }

    /// Returns the immediate halfword that ends before the register bits in byte 4.
    #[inline(always)]
    const fn middle_halfword(self) -> u16 {
        (self.low(2).number() as u16) << 12
            | (self.byte(3) as u16) << 4
            | self.high(4).number() as u16
    }
}

formats! {
    /// A vector register, a storage operand with an index, and a mask.
    Vrx {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The address of the second operand.
        a2: Address = |i| Address { index: i.low(1), ..i.base::<false>() },
        /// The mask.
        m3: Register = |i| i.high(4),
    }

    /// A vector register, and a storage operand for which the index is in a vector register.
    Vrv {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The register with the index.
        v2: VectorRegister = |i| i.vector(1),
        /// The address of the second operand, without the index.
        a2: Address = |i| i.base::<false>(),
        /// The number of the element.
        m3: Register = |i| i.high(4),
    }

    /// Two vector registers, an address and a mask.
    VrsA {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(1),
        /// The address of the second operand, or a number.
        a2: Address = |i| i.base::<false>(),
        /// The mask.
        m4: Register = |i| i.high(4),
    }

    /// A vector register, a general register, an address and a mask.
    VrsB {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The third operand.
        r3: Register = |i| i.low(1),
        /// The address of the second operand, or a number.
        a2: Address = |i| i.base::<false>(),
        /// The mask.
        m4: Register = |i| i.high(4),
    }

    /// A general register, a vector register, an address and a mask.
    VrsC {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(1),
        /// A number.
        a2: Address = |i| i.base::<false>(),
        /// The mask.
        m4: Register = |i| i.high(4),
    }

    /// A vector register, a 16-bit immediate operand and a mask.
    VriA {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
        /// The mask.
        m3: Register = |i| i.high(4),
    }

    /// A vector register, two immediate bytes and a mask.
    VriB {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The first immediate byte.
        i2: u8 = |i| i.byte(2),
        /// The second immediate byte.
        i3: u8 = |i| i.byte(3),
        /// The mask.
        m4: Register = |i| i.high(4),
    }

    /// Two vector registers, a 16-bit immediate operand and a mask.
    VriC {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(1),
        /// The immediate operand.
        i2: u16 = |i| i.halfword(2),
        /// The mask.
        m4: Register = |i| i.high(4),
    }

    /// Three vector registers, an immediate byte and a mask.
    VriD {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The immediate byte.
        i4: u8 = |i| i.byte(3),
        /// The mask.
        m5: Register = |i| i.high(4),
    }

    /// Two vector registers, a 12-bit immediate operand and two masks.
    VriE {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The immediate operand.
        i3: u16 = |i| i.halfword(2) >> 4,
        /// The mask that selects the size of the elements.
        m4: Register = |i| i.high(4),
        /// The second mask.
        m5: Register = |i| i.low(3),
    }

    /// Three vector registers, a mask and an immediate byte.
    VriF {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The immediate byte.
        i4: u8 = |i| i.middle_byte(),
        /// The mask.
        m5: Register = |i| i.high(3),
    }

    /// Two vector registers, two immediate bytes and a mask.
    VriG {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The first immediate byte.
        i3: u8 = |i| i.middle_byte(),
        /// The second immediate byte.
        i4: u8 = |i| i.byte(2),
        /// The mask.
        m5: Register = |i| i.high(3),
    }

    /// A vector register, a 16-bit immediate operand and four immediate bits.
    VriH {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The immediate operand.
        i2: u16 = |i| i.halfword(2),
        /// The immediate bits.
        i3: u8 = |i| i.high(4).number(),
    }

    /// A vector register, a general register, an immediate byte and a mask.
    VriI {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        r2: Register = |i| i.low(1),
        /// The immediate byte.
        i3: u8 = |i| i.middle_byte(),
        /// The mask.
        m4: Register = |i| i.high(3),
    }

    /// Two vector registers, an immediate byte and a mask.
    VriJ {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The immediate byte.
        i3: u8 = |i| i.middle_byte(),
        /// The mask.
        m4: Register = |i| i.high(3),
    }

    /// Four vector registers and an immediate byte.
    VriK {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The fourth operand.
        v4: VectorRegister = |i| i.vector(3),
        /// The immediate byte.
        i5: u8 = |i| i.byte(3),
    }

    /// Two vector registers and a 16-bit immediate operand.
    VriL {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(1),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(2),
        /// The immediate operand.
        i3: u16 = |i| i.middle_halfword(),
    }

    /// Two vector registers and three masks.
    VrrA {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The mask that selects the size of the elements.
        m3: Register = |i| i.high(4),
        /// The second mask.
        m4: Register = |i| i.low(3),
        /// The third mask.
        m5: Register = |i| i.high(3),
    }

    /// Three vector registers and two masks.
    VrrB {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The mask that selects the size of the elements.
        m4: Register = |i| i.high(4),
        /// The second mask.
        m5: Register = |i| i.high(3),
    }

    /// Three vector registers and three masks.
    VrrC {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The mask that selects the size of the elements.
        m4: Register = |i| i.high(4),
        /// The second mask.
        m5: Register = |i| i.low(3),
        /// The third mask.
        m6: Register = |i| i.high(3),
    }

    /// Four vector registers and two masks.
    VrrD {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The fourth operand.
        v4: VectorRegister = |i| i.vector(3),
        /// The mask that selects the size of the elements.
        m5: Register = |i| i.low(2),
        /// The second mask.
        m6: Register = |i| i.high(3),
    }

    /// Four vector registers and two masks, in different places.
    VrrE {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The fourth operand.
        v4: VectorRegister = |i| i.vector(3),
        /// The first mask.
        m5: Register = |i| i.low(3),
        /// The second mask. It can select the size of the elements.
        m6: Register = |i| i.low(2),
    }

    /// A vector register and two general registers.
    VrrF {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        r2: Register = |i| i.low(1),
        /// The third operand.
        r3: Register = |i| i.high(2),
    }

    /// A vector register and a 16-bit immediate operand.
    VrrG {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(1),
        /// The immediate operand.
        i2: u16 = |i| i.middle_halfword(),
    }

    /// Two vector registers and a mask, without a register for a result.
    VrrH {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(1),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(2),
        /// The mask.
        m3: Register = |i| i.high(3),
    }

    /// A general register, a vector register and two masks.
    VrrI {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The first mask.
        m3: Register = |i| i.high(3),
        /// The second mask.
        m4: Register = |i| i.low(3),
    }

    /// Three vector registers and a mask.
    VrrJ {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The third operand.
        v3: VectorRegister = |i| i.vector(2),
        /// The mask.
        m4: Register = |i| i.high(3),
    }

    /// Two vector registers and a mask.
    VrrK {
        /// The first operand.
        v1: VectorRegister = |i| i.vector(0),
        /// The second operand.
        v2: VectorRegister = |i| i.vector(1),
        /// The mask.
        m3: Register = |i| i.high(3),
    }

    /// A vector register, an address, and a general register with the length.
    VrsD {
        /// The first operand.
        v1: VectorRegister = |i| i.last_vector(),
        /// The address of the second operand.
        a2: Address = |i| i.base::<false>(),
        /// The third operand.
        r3: Register = |i| i.low(1),
    }

    /// A vector register, an address and an immediate byte.
    Vsi {
        /// The first operand.
        v1: VectorRegister = |i| i.last_vector(),
        /// The address of the second operand.
        a2: Address = |i| i.base::<false>(),
        /// The immediate byte.
        i3: u8 = |i| i.byte(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_4_extends_the_register_numbers() {
        let op = VrrD::decode(Instruction(0xE712_3450_7FAA_0000));
        let numbers = [op.v1, op.v2, op.v3, op.v4].map(VectorRegister::number);
        assert_eq!(numbers, [17, 18, 19, 23]);
        assert_eq!((op.m5.number(), op.m6.number()), (4, 5));
        let op = VrrC::decode(Instruction(0xE712_3056_7AF3_0000));
        assert_eq!([op.v1, op.v2, op.v3].map(VectorRegister::number), [17, 2, 19]);
        assert_eq!([op.m4, op.m5, op.m6].map(Register::number), [7, 6, 5]);
        let op = Vrx::decode(Instruction(0xE712_3FFF_1800_0000));
        assert_eq!((op.v1.number(), op.a2.index.number(), op.a2.base.number()), (17, 2, 3));
        assert_eq!((op.a2.displacement, op.m3.number()), (0xFFF, 1));
    }
}
