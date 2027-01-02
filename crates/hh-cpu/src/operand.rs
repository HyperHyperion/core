// SPDX-License-Identifier: QPL-1.0

//! The integer types that instructions use as operands.
//!
//! An instruction handler is generic. These types tell it the size of its
//! operand, and how to extend the operand to the size of a register. For
//! example, `AGF` adds an `i32` operand to a `u64` register, and `ALGF` adds a
//! `u32` operand.

use hh_storage::{Addressing, MainStorage, StorageInt};

/// An integer in storage, in a register or in an instruction.
pub trait Operand: Copy + 'static {
    /// The number of bytes.
    const SIZE: u64;

    /// Loads the integer from storage.
    ///
    /// - `storage`: main storage.
    /// - `address`: the absolute address of the first byte.
    fn load(storage: &MainStorage, address: u64) -> Result<Self, Addressing>;

    /// Stores the integer.
    ///
    /// - `storage`: main storage.
    /// - `address`: the absolute address of the first byte.
    fn store(self, storage: &MainStorage, address: u64) -> Result<(), Addressing>;

    /// Makes the integer from the low bits of a number.
    ///
    /// - `bits`: the number.
    fn from_bits(bits: u64) -> Self;

    /// Makes the integer from its part of a register.
    ///
    /// - `register`: the register.
    #[inline(always)]
    fn from_register(register: u64) -> Self {
        Self::from_bits(register)
    }

    /// Returns the bits of the integer, with zeros on the left.
    fn to_bits(self) -> u64;
}

/// Implements [`Operand`] for types, each with the unsigned type of that size.
macro_rules! operand {
    ($($type:ty as $unsigned:ty),* $(,)?) => {$(
        impl Operand for $type {
            const SIZE: u64 = size_of::<$type>() as u64;

            #[inline(always)]
            fn load(storage: &MainStorage, address: u64) -> Result<Self, Addressing> {
                Ok(storage.load::<$unsigned>(address)? as Self)
            }

            #[inline(always)]
            fn store(self, storage: &MainStorage, address: u64) -> Result<(), Addressing> {
                storage.store(address, self as $unsigned)
            }

            #[inline(always)]
            fn from_bits(bits: u64) -> Self {
                bits as Self
            }

            #[inline(always)]
            fn to_bits(self) -> u64 {
                (self as $unsigned).into()
            }
        }
    )*};
}

operand!(
    u8 as u8, u16 as u16, u32 as u32, u64 as u64, i8 as u8, i16 as u16, i32 as u32, i64 as u64,
);

/// The part of a general register that an instruction changes: `u32`, `u64` or
/// [`HighWord`].
pub trait Word: Operand + Ord + Default + Extend<Self> {
    /// The number of bits.
    const BITS: u32;
    /// The sign bit.
    const SIGN: Self;
    /// The integer type for the bits in storage.
    type Integer: StorageInt + Default + Into<u64>;

    /// Returns the bits as an integer for storage.
    fn to_integer(self) -> Self::Integer;

    /// Returns the register after the instruction changes this part of it.
    ///
    /// - `register`: the register before the change.
    fn into_register(self, register: u64) -> u64;

    /// Adds, and returns also the carry.
    ///
    /// - `other`: the number to add.
    fn carrying_add(self, other: Self) -> (Self, bool);

    /// Multiplies, and ignores the high part of the product.
    ///
    /// - `other`: the number to multiply by.
    fn multiply(self, other: Self) -> Self;

    /// Returns the bits that are one in both numbers.
    ///
    /// - `other`: the other number.
    fn and(self, other: Self) -> Self;

    /// Returns the bits that are one in one or both numbers.
    ///
    /// - `other`: the other number.
    fn or(self, other: Self) -> Self;

    /// Returns the bits that are different in the two numbers.
    ///
    /// - `other`: the other number.
    fn xor(self, other: Self) -> Self;

    /// Returns true if the sign bit is one.
    #[inline(always)]
    fn is_negative(self) -> bool {
        self >= Self::SIGN
    }

    /// Returns the number with all bits inverted.
    fn not(self) -> Self;

    /// Returns the number as a signed number.
    fn to_signed(self) -> i64;

    /// Replaces an integer in storage if it is equal to `self`, as one
    /// interlocked operation. It returns the integer before the change.
    ///
    /// - `new`: the new value.
    /// - `storage`: main storage.
    /// - `address`: the absolute address, a multiple of the size.
    fn compare_and_swap(
        self,
        new: Self,
        storage: &MainStorage,
        address: u64,
    ) -> Result<Self, Addressing>;
}

/// Implements [`Word`] for the two register sizes.
macro_rules! word {
    ($($type:ty as $signed:ty, $register:ident => $into:expr);* $(;)?) => {$(
        impl Word for $type {
            const BITS: u32 = <$type>::BITS;
            const SIGN: Self = 1 << (<$type>::BITS - 1);
            type Integer = Self;

            #[inline(always)]
            fn to_integer(self) -> Self {
                self
            }

            #[inline(always)]
            fn into_register(self, $register: u64) -> u64 {
                let into: fn(Self, u64) -> u64 = $into;
                into(self, $register)
            }

            #[inline(always)]
            fn carrying_add(self, other: Self) -> (Self, bool) {
                self.overflowing_add(other)
            }

            #[inline(always)]
            fn multiply(self, other: Self) -> Self {
                self.wrapping_mul(other)
            }

            #[inline(always)]
            fn and(self, other: Self) -> Self {
                self & other
            }

            #[inline(always)]
            fn or(self, other: Self) -> Self {
                self | other
            }

            #[inline(always)]
            fn xor(self, other: Self) -> Self {
                self ^ other
            }

            #[inline(always)]
            fn not(self) -> Self {
                !self
            }

            #[inline(always)]
            fn to_signed(self) -> i64 {
                (self as $signed).into()
            }

            #[inline(always)]
            fn compare_and_swap(
                self,
                new: Self,
                storage: &MainStorage,
                address: u64,
            ) -> Result<Self, Addressing> {
                storage.compare_and_swap(address, self, new)
            }
        }
    )*};
}

word! {
    u32 as i32, register => |value, register| register & 0xFFFF_FFFF_0000_0000 | u64::from(value);
    u64 as i64, _register => |value, _| value;
}

/// An operand that the CPU extends to the size of a register part.
///
/// A signed type extends its sign. An unsigned type gets zeros on the left.
pub trait Extend<W>: Operand {
    /// Returns the extended number.
    fn extend(self) -> W;
}

/// Implements [`Extend`] for each pair of an operand and a register part.
macro_rules! extend {
    ($($word:ty: $($type:ty),*);* $(;)?) => {$($(
        impl Extend<$word> for $type {
            #[inline(always)]
            fn extend(self) -> $word {
                self as $word
            }
        }
    )*)*};
}

extend! {
    u32: u8, u16, u32, i8, i16, i32;
    u64: u8, u16, u32, u64, i8, i16, i32, i64;
}

/// The high half of a 64-bit register, as a 32-bit number. It has the arithmetic of
/// `u32`, but a different place in the register. Thus the handlers for 32-bit
/// numbers can also operate on the high half.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct HighWord(pub u32);

impl Operand for HighWord {
    const SIZE: u64 = u32::SIZE;

    #[inline(always)]
    fn load(storage: &MainStorage, address: u64) -> Result<Self, Addressing> {
        storage.load(address).map(Self)
    }

    #[inline(always)]
    fn store(self, storage: &MainStorage, address: u64) -> Result<(), Addressing> {
        storage.store(address, self.0)
    }

    #[inline(always)]
    fn from_bits(bits: u64) -> Self {
        Self(bits as u32)
    }

    #[inline(always)]
    fn from_register(register: u64) -> Self {
        Self((register >> 32) as u32)
    }

    #[inline(always)]
    fn to_bits(self) -> u64 {
        self.0.into()
    }
}

impl Word for HighWord {
    const BITS: u32 = u32::BITS;
    const SIGN: Self = Self(u32::SIGN);
    type Integer = u32;

    #[inline(always)]
    fn to_integer(self) -> u32 {
        self.0
    }

    #[inline(always)]
    fn into_register(self, register: u64) -> u64 {
        u64::from(self.0) << 32 | register & 0xFFFF_FFFF
    }

    #[inline(always)]
    fn carrying_add(self, other: Self) -> (Self, bool) {
        let (sum, carry) = self.0.overflowing_add(other.0);
        (Self(sum), carry)
    }

    #[inline(always)]
    fn multiply(self, other: Self) -> Self {
        Self(self.0.multiply(other.0))
    }

    #[inline(always)]
    fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[inline(always)]
    fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    fn xor(self, other: Self) -> Self {
        Self(self.0 ^ other.0)
    }

    #[inline(always)]
    fn not(self) -> Self {
        Self(!self.0)
    }

    #[inline(always)]
    fn to_signed(self) -> i64 {
        self.0.to_signed()
    }

    #[inline(always)]
    fn compare_and_swap(
        self,
        new: Self,
        storage: &MainStorage,
        address: u64,
    ) -> Result<Self, Addressing> {
        storage.compare_and_swap(address, self.0, new.0).map(Self)
    }
}

impl Extend<Self> for HighWord {
    #[inline(always)]
    fn extend(self) -> Self {
        self
    }
}

/// Implements [`Extend`] to the high half of a register.
macro_rules! extend_to_high_word {
    ($($type:ty),*) => {$(
        impl Extend<HighWord> for $type {
            #[inline(always)]
            fn extend(self) -> HighWord {
                HighWord(self as u32)
            }
        }
    )*};
}

extend_to_high_word!(u8, u16, u32, i8, i16, i32);
