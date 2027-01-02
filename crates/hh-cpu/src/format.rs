// SPDX-License-Identifier: QPL-1.0
// INSTFMTS.H   (C) Copyright Jan Jaeger, 2000-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from instfmts.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instruction formats.
//!
//! Each format is a type that holds the decoded operands. An instruction
//! handler takes the format as a parameter. Thus the handler does not decode,
//! and the instruction table cannot use an incorrect format for it.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::operand::Operand;
use crate::program::Trap;

pub use vector::*;

/// The bytes of one instruction. The first byte is in the high bits. The bits
/// after the end of the instruction are zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction(pub u64);

impl Instruction {
    /// Makes an instruction from its bytes.
    ///
    /// - `bytes`: the bytes, with the first one in the high bits. The function sets the bytes
    ///   after the end of the instruction to zero.
    /// - `length`: the length of the instruction in bytes.
    #[inline(always)]
    pub(crate) const fn from_bytes(bytes: u64, length: u8) -> Self {
        Self(bytes & u64::MAX << (64 - 8 * length as u32))
    }

    /// Returns the instruction length in bytes: 2, 4 or 6.
    ///
    /// - `first`: the first byte of the instruction.
    #[inline(always)]
    pub const fn length_of(first: u8) -> u8 {
        // Bits 0-1 of the operation code are 00 for 2, 01 or 10 for 4, 11 for 6. Each digit of
        // the constant is one of the lengths.
        (0x6442_u16 >> (first >> 6 << 2)) as u8 & 15
    }

    /// Returns the length of this instruction in bytes.
    #[inline(always)]
    pub const fn length(self) -> u8 {
        Self::length_of(self.byte(0))
    }

    /// Returns one byte.
    ///
    /// - `index`: the byte number, 0 to 5.
    #[inline(always)]
    pub const fn byte(self, index: u32) -> u8 {
        (self.0 >> (56 - index * 8)) as u8
    }

    /// Returns two bytes, as an unsigned number.
    ///
    /// - `index`: the number of the first byte, 0 to 4.
    #[inline(always)]
    pub const fn halfword(self, index: u32) -> u16 {
        (self.0 >> (48 - index * 8)) as u16
    }

    /// Returns the high four bits of a byte, as a register.
    ///
    /// - `index`: the byte number, 0 to 5.
    #[inline(always)]
    const fn high(self, index: u32) -> Register {
        Register(self.byte(index) >> 4)
    }

    /// Returns the low four bits of a byte, as a register.
    ///
    /// - `index`: the byte number, 0 to 5.
    #[inline(always)]
    const fn low(self, index: u32) -> Register {
        Register(self.byte(index) & 15)
    }

    /// Decodes a base register and a displacement in bytes 2 to 4.
    ///
    /// - `LONG`: true if the displacement has 20 bits, and false for 12 bits.
    #[inline(always)]
    const fn base<const LONG: bool>(self) -> Address {
        let low = self.halfword(2) as i32 & 0xFFF;
        let high = if LONG { (self.byte(4) as i8 as i32) << 12 } else { 0 };
        Address { base: self.high(2), index: Register(0), displacement: high | low }
    }
}

/// The number of a register, 0 to 15. Some instructions use the same four bits
/// as a mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Register(u8);

impl Register {
    /// Makes a register number from the low four bits of a number.
    ///
    /// - `number`: the number.
    #[inline(always)]
    pub const fn new(number: u8) -> Self {
        Self(number & 15)
    }

    /// Returns the number.
    #[inline(always)]
    pub const fn number(self) -> u8 {
        self.0 & 15
    }

    /// Returns the number as an array index. It is always less than 16.
    #[inline(always)]
    pub const fn index(self) -> usize {
        self.number() as usize
    }

    /// Returns the next register. Register 0 comes after register 15.
    #[inline(always)]
    pub const fn next(self) -> Self {
        Self::new(self.0 + 1)
    }
}

/// An operand address before the CPU calculates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    /// The base register. Register 0 means no base.
    pub base: Register,
    /// The index register. Register 0 means no index.
    pub index: Register,
    /// The displacement.
    pub displacement: i32,
}

/// An instruction format.
pub trait Format: Copy + 'static {
    /// Decodes the operands of an instruction.
    ///
    /// - `instruction`: the bytes of the instruction.
    fn decode(instruction: Instruction) -> Self;
}

/// Defines instruction formats.
macro_rules! formats {
    ($(
        $(#[$doc:meta])*
        $name:ident $(<$long:ident>)? { $($(#[$field_doc:meta])* $field:ident: $type:ty = $decode:expr),* $(,)? }
    )*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name $(<const $long: bool = false>)? {
            $($(#[$field_doc])* pub $field: $type,)*
        }

        impl $(<const $long: bool>)? Format for $name $(<$long>)? {
            #[inline(always)]
            fn decode(instruction: Instruction) -> Self {
                Self { $($field: {
                    let decode: fn(Instruction) -> $type = $decode;
                    decode(instruction)
                },)* }
            }
        }
    )*};
}

mod vector;

formats! {
    /// One immediate byte.
    I {
        /// The immediate byte.
        i: u8 = |i| i.byte(1),
    }

    /// Two registers. `EXTENDED` selects the [`Rre`] format.
    Rr<EXTENDED> {
        /// The first operand.
        r1: Register = |i| i.high(if EXTENDED { 3 } else { 1 }),
        /// The second operand.
        r2: Register = |i| i.low(if EXTENDED { 3 } else { 1 }),
    }

    /// A register and a storage operand with an index. `LONG` selects [`Rxy`].
    Rx<LONG> {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The address of the second operand.
        a2: Address = |i| Address { index: i.low(1), ..i.base::<LONG>() },
    }

    /// Two registers and a storage operand. `LONG` selects [`Rsy`].
    Rs<LONG> {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The third operand, or a mask.
        r3: Register = |i| i.low(1),
        /// The address of the second operand.
        a2: Address = |i| i.base::<LONG>(),
    }

    /// A storage operand and an immediate byte. `LONG` selects [`Siy`].
    Si<LONG> {
        /// The address of the first operand.
        a1: Address = |i| i.base::<LONG>(),
        /// The immediate byte.
        i2: u8 = |i| i.byte(1),
    }

    /// A storage operand.
    S {
        /// The address of the operand.
        a2: Address = |i| i.base::<false>(),
    }

    /// Two storage operands of the same length.
    Ss {
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The address of the second operand.
        a2: Address = |i| Instruction(i.0 << 16).base::<false>(),
        /// The number of bytes, 1 to 256.
        length: u64 = |i| u64::from(i.byte(1)) + 1,
    }

    /// Two storage operands, each with its own length.
    Ss2 {
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The address of the second operand.
        a2: Address = |i| Instruction(i.0 << 16).base::<false>(),
        /// The number of bytes in the first operand, 1 to 16.
        length1: u64 = |i| u64::from(i.byte(1) >> 4) + 1,
        /// The number of bytes in the second operand, 1 to 16.
        length2: u64 = |i| u64::from(i.byte(1) & 15) + 1,
    }

    /// A storage operand with its own length.
    Rsl {
        /// The address of the operand.
        a1: Address = |i| i.base::<false>(),
        /// The number of bytes, 1 to 16.
        length: u64 = |i| u64::from(i.byte(1) >> 4) + 1,
    }

    /// Two storage operands, in an instruction whose operation code has two bytes.
    Sse {
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The address of the second operand.
        a2: Address = |i| Instruction(i.0 << 16).base::<false>(),
    }

    /// Two registers and a 16-bit immediate operand.
    Rsi {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The third operand.
        r3: Register = |i| i.low(1),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
    }

    /// A register and a 16-bit immediate operand.
    Ri {
        /// The first operand, or a mask.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
    }

    /// A register and a 32-bit immediate operand.
    Ril {
        /// The first operand, or a mask.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i32 = |i| (i.0 >> 16) as i32,
    }
}

formats! {
    /// Three registers and a mask. The instruction reads the second and the third
    /// operand, and writes the first operand.
    RrfA {
        /// The first operand.
        r1: Register = |i| i.high(3),
        /// The second operand.
        r2: Register = |i| i.low(3),
        /// The third operand.
        r3: Register = |i| i.high(2),
        /// The mask.
        m4: Register = |i| i.low(2),
    }

    /// Two registers and a mask.
    RrfC {
        /// The first operand.
        r1: Register = |i| i.high(3),
        /// The second operand.
        r2: Register = |i| i.low(3),
        /// The mask.
        m3: Register = |i| i.high(2),
    }

    /// Two registers and two masks.
    RrfE {
        /// The first operand.
        r1: Register = |i| i.high(3),
        /// The second operand.
        r2: Register = |i| i.low(3),
        /// The first mask.
        m3: Register = |i| i.high(2),
        /// The second mask.
        m4: Register = |i| i.low(2),
    }

    /// Three registers. The instruction uses the first operand also as a source.
    Rrd {
        /// The first operand.
        r1: Register = |i| i.high(2),
        /// The second operand.
        r2: Register = |i| i.low(3),
        /// The third operand.
        r3: Register = |i| i.high(3),
    }

    /// A register, a storage operand with an index, and a mask.
    RxeM {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The address of the second operand.
        a2: Address = |i| Address { index: i.low(1), ..i.base::<false>() },
        /// The mask.
        m3: Register = |i| i.high(4),
    }

    /// Two registers and a storage operand with an index.
    Rxf {
        /// The first operand.
        r1: Register = |i| i.high(4),
        /// The third operand.
        r3: Register = |i| i.high(1),
        /// The address of the second operand.
        a2: Address = |i| Address { index: i.low(1), ..i.base::<false>() },
    }

    /// A register, a mask, and a storage operand with its own length.
    RslB {
        /// The first operand.
        r1: Register = |i| i.high(4),
        /// The mask.
        m3: Register = |i| i.low(4),
        /// The address of the second operand.
        a2: Address = |i| i.base::<false>(),
        /// The number of bytes, 1 to 256.
        length: u64 = |i| u64::from(i.byte(1)) + 1,
    }

    /// A register and a storage operand at an address relative to the instruction.
    RilB {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The distance from the instruction, in halfwords.
        i2: i32 = |i| (i.0 >> 16) as i32,
    }

    /// A storage operand and a 16-bit immediate operand.
    Sil {
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(4) as i16,
    }

    /// Two storage operands and a register.
    Ssf {
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The address of the second operand.
        a2: Address = |i| Instruction(i.0 << 16).base::<false>(),
        /// The third operand.
        r3: Register = |i| i.high(1),
    }

    /// Two storage operands, and two registers with a length and an access key.
    SsD {
        /// The register with the length.
        r1: Register = |i| i.high(1),
        /// The register with the access key.
        r3: Register = |i| i.low(1),
        /// The address of the first operand.
        a1: Address = |i| i.base::<false>(),
        /// The address of the second operand.
        a2: Address = |i| Instruction(i.0 << 16).base::<false>(),
    }

    /// Two registers and two storage operands.
    SsE {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The third operand.
        r3: Register = |i| i.low(1),
        /// The address of the second operand.
        a2: Address = |i| i.base::<false>(),
        /// The address of the fourth operand.
        a4: Address = |i| Instruction(i.0 << 16).base::<false>(),
    }

    /// A register, a 16-bit immediate operand and a mask.
    RieA {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
        /// The mask.
        m3: Register = |i| i.high(4),
    }

    /// Two registers, a mask and a relative branch address.
    RieB {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The second operand.
        r2: Register = |i| i.low(1),
        /// The mask.
        m3: Register = |i| i.high(4),
        /// The distance to the branch target, in halfwords.
        i4: i16 = |i| i.halfword(2) as i16,
    }

    /// A register, an immediate byte, a mask and a relative branch address.
    RieC {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i8 = |i| i.byte(4) as i8,
        /// The mask.
        m3: Register = |i| i.low(1),
        /// The distance to the branch target, in halfwords.
        i4: i16 = |i| i.halfword(2) as i16,
    }

    /// Two registers and a 16-bit immediate operand. The instruction reads the third
    /// operand, and writes the first operand.
    RieD {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The third operand.
        r3: Register = |i| i.low(1),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
    }

    /// Two registers and three immediate bytes that select bits.
    RieF {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The second operand.
        r2: Register = |i| i.low(1),
        /// The first selected bit.
        i3: u8 = |i| i.byte(2),
        /// The last selected bit.
        i4: u8 = |i| i.byte(3),
        /// The rotate count.
        i5: u8 = |i| i.byte(4),
    }

    /// A register, a 16-bit immediate operand and a mask in byte 1.
    RieG {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i16 = |i| i.halfword(2) as i16,
        /// The mask.
        m3: Register = |i| i.low(1),
    }

    /// Two registers, a mask and a branch address.
    Rrs {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The second operand.
        r2: Register = |i| i.low(1),
        /// The mask.
        m3: Register = |i| i.high(4),
        /// The branch address.
        a4: Address = |i| i.base::<false>(),
    }

    /// A register, an immediate byte, a mask and a branch address.
    Ris {
        /// The first operand.
        r1: Register = |i| i.high(1),
        /// The immediate operand.
        i2: i8 = |i| i.byte(4) as i8,
        /// The mask.
        m3: Register = |i| i.low(1),
        /// The branch address.
        a4: Address = |i| i.base::<false>(),
    }
}

/// No operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct E;

impl Format for E {
    fn decode(_instruction: Instruction) -> Self {
        Self
    }
}

/// Two registers, in an instruction of four bytes.
pub type Rre = Rr<true>;
/// A register and a storage operand with a 20-bit displacement.
pub type Rxy = Rx<true>;
/// Two registers and a storage operand with a 20-bit displacement.
pub type Rsy = Rs<true>;
/// A storage operand with a 20-bit displacement, and an immediate byte.
pub type Siy = Si<true>;

/// A format with a register operand, and a second operand that the instruction
/// only reads. The second operand can be in a register, in storage, or in the
/// instruction. Thus one handler can execute `AR`, `A` and `AHI`.
pub trait SecondOperand: Format {
    /// Returns the register of the first number.
    fn first(&self) -> Register;

    /// Returns the register for the result. Usually this is the register of the
    /// first number.
    #[inline(always)]
    fn target(&self) -> Register {
        self.first()
    }

    /// Reads the second operand.
    ///
    /// - `M`: the type of the operand.
    /// - `cpu`: the CPU that executes the instruction.
    fn second<A: Arch, M: Operand>(&self, cpu: &mut Cpu<A>) -> Result<M, Trap>;
}

/// Implements [`SecondOperand`].
///
/// - `$first`, `$target`: the fields for the first number and the result.
/// - `$second`: reads the second operand.
macro_rules! second_operand {
    ($($format:ident $(<$long:ident>)?: $first:ident $(=> $target:ident)?,
        |$op:ident, $cpu:ident| $second:expr;)*) => {$(
        impl $(<const $long: bool>)? SecondOperand for $format $(<$long>)? {
            #[inline(always)]
            fn first(&self) -> Register {
                self.$first
            }

            $(#[inline(always)]
            fn target(&self) -> Register {
                self.$target
            })?

            #[inline(always)]
            fn second<A: Arch, M: Operand>(&self, cpu: &mut Cpu<A>) -> Result<M, Trap> {
                // A function pointer here would prevent that the compiler puts all code
                // of a handler into one function.
                let ($op, $cpu) = (self, cpu);
                $second
            }
        }
    )*};
}

second_operand! {
    // The second operand is in a register.
    Rr<EXTENDED>: r1, |op, cpu| Ok(cpu.register(op.r2));
    RrfC: r1, |op, cpu| Ok(cpu.register(op.r2));
    RieB: r1, |op, cpu| Ok(cpu.register(op.r2));
    Rrs: r1, |op, cpu| Ok(cpu.register(op.r2));
    RrfA: r2 => r1, |op, cpu| Ok(cpu.register(op.r3));

    // The second operand is in storage.
    Rx<LONG>: r1, |op, cpu| cpu.fetch(cpu.operand(op.a2));
    Rs<LONG>: r1, |op, cpu| cpu.fetch(cpu.operand(op.a2));
    RilB: r1, |op, cpu| {
        let at = cpu.relative_operand(op.i2);
        cpu.require_alignment(at.address, M::SIZE)?;
        cpu.fetch(at)
    };

    // The second operand is in the instruction.
    Ri: r1, |op, _cpu| Ok(immediate(op.i2));
    Ril: r1, |op, _cpu| Ok(immediate(op.i2));
    RieA: r1, |op, _cpu| Ok(immediate(op.i2));
    RieC: r1, |op, _cpu| Ok(immediate(op.i2));
    RieG: r1, |op, _cpu| Ok(immediate(op.i2));
    Ris: r1, |op, _cpu| Ok(immediate(op.i2));
    RieD: r3 => r1, |op, _cpu| Ok(immediate(op.i2));
}

/// Changes an immediate operand into the type that the instruction uses. A signed
/// type extends the sign. An unsigned type of the same size does not.
///
/// - `value`: the immediate operand.
#[inline(always)]
pub fn immediate<M: Operand>(value: impl Into<i64>) -> M {
    M::from_bits(value.into() as u64)
}

/// A format with a mask that selects condition codes.
pub trait Masked: SecondOperand {
    /// Returns the mask. Its high bit selects condition code 0.
    fn mask(&self) -> Register;
}

/// Implements [`Masked`]. `$mask` is the field.
macro_rules! masked {
    ($($format:ty: $mask:ident),* $(,)?) => {$(
        impl Masked for $format {
            #[inline(always)]
            fn mask(&self) -> Register {
                self.$mask
            }
        }
    )*};
}

masked!(RrfC: m3, RieA: m3, RieB: m3, RieC: m3, RieG: m3, Rrs: m3, Ris: m3, Rsy: r3);

/// A format with a comparison and a branch address.
pub trait Branch: Masked {
    /// Returns the branch address.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn branch_target<A: Arch>(&self, cpu: &Cpu<A>) -> u64;
}

/// Implements [`Branch`].
macro_rules! branch {
    ($($format:ty: $target:expr;)*) => {$(
        impl Branch for $format {
            #[inline(always)]
            fn branch_target<A: Arch>(&self, cpu: &Cpu<A>) -> u64 {
                let target: fn(&Self, &Cpu<A>) -> u64 = $target;
                target(self, cpu)
            }
        }
    )*};
}

branch! {
    RieB: |op, cpu| cpu.relative_address(op.i4.into());
    RieC: |op, cpu| cpu.relative_address(op.i4.into());
    Rrs: |op, cpu| cpu.address(op.a4);
    Ris: |op, cpu| cpu.address(op.a4);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes an instruction from six bytes.
    fn instruction(bytes: u64) -> Instruction {
        Instruction(bytes << 16)
    }

    #[test]
    fn length_comes_from_the_first_two_bits() {
        let lengths = [0x00, 0x3F, 0x40, 0x7F, 0x80, 0xBF, 0xC0, 0xFF].map(Instruction::length_of);
        assert_eq!(lengths, [2, 2, 4, 4, 4, 4, 6, 6]);
    }

    #[test]
    fn storage_formats() {
        let op = Rx::<false>::decode(instruction(0x4112_3FFF_0000));
        assert_eq!((op.r1.number(), op.a2.index.number(), op.a2.base.number()), (1, 2, 3));
        assert_eq!(op.a2.displacement, 0xFFF);
        // The low 12 bits come first, then the signed high 8 bits.
        let op = Rxy::decode(instruction(0xE312_3FFF_FF71));
        assert_eq!(op.a2.displacement, -1);
        let op = Rxy::decode(instruction(0xE312_3001_8071));
        assert_eq!(op.a2.displacement, -0x8_0000 + 1);
        let op = Ss2::decode(instruction(0xF2F0_1234_5678));
        assert_eq!((op.length1, op.length2), (16, 1));
        let op = Ss::decode(instruction(0xD2FF_1234_5678));
        assert_eq!((op.length, op.a1.displacement, op.a2.displacement), (256, 0x234, 0x678));
        assert_eq!((op.a1.base.number(), op.a2.base.number()), (1, 5));
    }

    #[test]
    fn register_and_immediate_formats() {
        let op = Rr::<false>::decode(instruction(0x1A56_0000_0000));
        assert_eq!((op.r1.number(), op.r2.number()), (5, 6));
        let op = Rre::decode(instruction(0xB904_0056_0000));
        assert_eq!((op.r1.number(), op.r2.number()), (5, 6));
        assert_eq!(Ri::decode(instruction(0xA72C_FFFE_0000)).i2, -2);
        assert_eq!(Ril::decode(instruction(0xC010_FFFF_FFFE)).i2, -2);
        assert_eq!(Register::new(15).next().number(), 0);
    }
}
