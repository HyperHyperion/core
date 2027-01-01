// SPDX-License-Identifier: QPL-1.0

//! The types of the elements of a vector.

use std::ops::{BitAnd, BitOr, BitXor, Not, Shl, Shr};

use super::Vector;

/// An integer that is an element of a vector.
///
/// The methods are the operations of one element. A handler applies them to all elements,
/// with [`Vector::map`] and [`Vector::zip`]. The compiler then makes one host vector
/// instruction, or a small number of them.
pub trait Element:
    Copy
    + Ord
    + Default
    + BitAnd<Output = Self>
    + BitOr<Output = Self>
    + BitXor<Output = Self>
    + Not<Output = Self>
    + Shl<u32, Output = Self>
    + Shr<u32, Output = Self>
    + 'static
{
    /// The number of bits.
    const BITS: u32;
    /// The number of elements in a vector.
    const COUNT: usize;
    /// The number that selects this size in the mask of an instruction.
    const SIZE_CODE: u8;
    /// An element in which all bits are one.
    const ONES: Self;

    /// All elements of a vector, in the order that they have in host storage.
    type Lanes: Copy + AsRef<[Self]> + AsMut<[Self]>;

    /// Divides a vector into its elements.
    ///
    /// - `vector`: the vector.
    fn split(vector: Vector) -> Self::Lanes;

    /// Makes a vector from its elements.
    ///
    /// - `lanes`: the elements.
    fn join(lanes: Self::Lanes) -> Vector;

    /// Makes an element from the low bits of a number.
    ///
    /// - `bits`: the number.
    fn truncate(bits: u128) -> Self;

    /// Returns the bits of the element as an unsigned number.
    fn zero_extend(self) -> u128;

    /// Returns the sum, without a carry.
    ///
    /// - `other`: the number to add.
    fn wrapping_add(self, other: Self) -> Self;

    /// Returns the difference, without a borrow.
    ///
    /// - `other`: the number to subtract.
    fn wrapping_sub(self, other: Self) -> Self;

    /// Returns the low half of the product.
    ///
    /// - `other`: the other factor.
    fn wrapping_mul(self, other: Self) -> Self;

    /// Returns the number with the opposite sign.
    fn wrapping_neg(self) -> Self;

    /// Returns the quotient, or `None` if the divisor is zero or the quotient does not fit.
    ///
    /// - `divisor`: the divisor.
    fn checked_div(self, divisor: Self) -> Option<Self>;

    /// Returns the remainder, or `None` if the divisor is zero or the quotient does not
    /// fit.
    ///
    /// - `divisor`: the divisor.
    fn checked_rem(self, divisor: Self) -> Option<Self>;

    /// Multiplies, adds, and returns the high half of the result.
    ///
    /// - `factor`: the other factor.
    /// - `addend`: the number to add to the product.
    fn multiply_add_high(self, factor: Self, addend: Self) -> Self;

    /// Moves the bits to the left. The bits that move out come in again on the right.
    ///
    /// - `count`: the number of bits.
    fn rotate_left(self, count: u32) -> Self;

    /// Returns the element with its bytes in the opposite order.
    fn swap_bytes(self) -> Self;

    /// Returns the number of bits that are one.
    fn count_ones(self) -> u32;

    /// Returns the number of zeros on the left.
    fn leading_zeros(self) -> u32;

    /// Returns the number of zeros on the right.
    fn trailing_zeros(self) -> u32;

    /// Returns an element in which all bits are one or all bits are zero.
    ///
    /// - `condition`: true for ones.
    #[inline(always)]
    fn mask(condition: bool) -> Self {
        if condition { Self::ONES } else { Self::default() }
    }

    /// Returns one or zero.
    ///
    /// - `condition`: true for one.
    #[inline(always)]
    fn flag(condition: bool) -> Self {
        Self::truncate(condition.into())
    }

    /// Returns a small number as an element.
    ///
    /// - `count`: the number.
    #[inline(always)]
    fn from_count(count: u32) -> Self {
        Self::truncate(count.into())
    }

    /// Returns the element as a shift count, which is less than the number of bits.
    #[inline(always)]
    fn shift_count(self) -> u32 {
        self.zero_extend() as u32 & (Self::BITS - 1)
    }

    /// Returns half of the sum of two elements and one. The sum has one bit more than the
    /// element.
    ///
    /// - `other`: the other element.
    #[inline(always)]
    fn average(self, other: Self) -> Self {
        (self | other).wrapping_sub((self ^ other) >> 1)
    }

    /// Returns the left half of the element as a number of the same type.
    #[inline(always)]
    fn even_half(self) -> Self {
        self >> (Self::BITS / 2)
    }

    /// Returns the right half of the element as a number of the same type.
    #[inline(always)]
    fn odd_half(self) -> Self {
        (self << (Self::BITS / 2)) >> (Self::BITS / 2)
    }
}

/// An element for which an element of double size exists.
pub trait Narrow: Element {
    /// The type of double size.
    type Wide: Element;

    /// Returns the same number as an element of double size.
    fn to_wide(self) -> Self::Wide;

    /// Returns the right half of an element of double size.
    ///
    /// - `wide`: the element.
    fn from_wide(wide: Self::Wide) -> Self;
}

/// Implements [`Element`].
///
/// - `$type`, `$count`: the type, and the number of elements.
/// - `$high`: the function that multiplies, adds, and returns the high half.
macro_rules! element {
    ($($type:ident: $count:literal, $unsigned:ident, $high:expr;)*) => {$(
        impl Element for $type {
            const BITS: u32 = <$type>::BITS;
            const COUNT: usize = $count;
            const SIZE_CODE: u8 = size_of::<$type>().trailing_zeros() as u8;
            const ONES: Self = !0;

            type Lanes = [Self; $count];

            #[inline(always)]
            fn split(vector: Vector) -> Self::Lanes {
                // SAFETY: Both types have 16 bytes, and all values of the bytes are valid.
                unsafe { std::mem::transmute(vector) }
            }

            #[inline(always)]
            fn join(lanes: Self::Lanes) -> Vector {
                // SAFETY: Both types have 16 bytes, and all values of the bytes are valid.
                unsafe { std::mem::transmute(lanes) }
            }

            #[inline(always)]
            fn truncate(bits: u128) -> Self {
                bits as Self
            }

            #[inline(always)]
            fn zero_extend(self) -> u128 {
                self as $unsigned as u128
            }

            #[inline(always)]
            fn wrapping_add(self, other: Self) -> Self {
                <$type>::wrapping_add(self, other)
            }

            #[inline(always)]
            fn wrapping_sub(self, other: Self) -> Self {
                <$type>::wrapping_sub(self, other)
            }

            #[inline(always)]
            fn wrapping_mul(self, other: Self) -> Self {
                <$type>::wrapping_mul(self, other)
            }

            #[inline(always)]
            fn wrapping_neg(self) -> Self {
                <$type>::wrapping_neg(self)
            }

            #[inline(always)]
            fn checked_div(self, divisor: Self) -> Option<Self> {
                <$type>::checked_div(self, divisor)
            }

            #[inline(always)]
            fn checked_rem(self, divisor: Self) -> Option<Self> {
                <$type>::checked_rem(self, divisor)
            }

            #[inline(always)]
            fn multiply_add_high(self, factor: Self, addend: Self) -> Self {
                let high: fn(Self, Self, Self) -> Self = $high;
                high(self, factor, addend)
            }

            #[inline(always)]
            fn rotate_left(self, count: u32) -> Self {
                <$type>::rotate_left(self, count)
            }

            #[inline(always)]
            fn swap_bytes(self) -> Self {
                <$type>::swap_bytes(self)
            }

            #[inline(always)]
            fn count_ones(self) -> u32 {
                <$type>::count_ones(self)
            }

            #[inline(always)]
            fn leading_zeros(self) -> u32 {
                <$type>::leading_zeros(self)
            }

            #[inline(always)]
            fn trailing_zeros(self) -> u32 {
                <$type>::trailing_zeros(self)
            }
        }
    )*};
}

/// Multiplies and adds in a type of double size, and returns the high half.
///
/// - `a`, `b`: the factors.
/// - `c`: the number to add.
#[inline(always)]
fn high_from_wide<E: Narrow>(a: E, b: E, c: E) -> E {
    let product = a.to_wide().wrapping_mul(b.to_wide());
    E::from_wide(product.wrapping_add(c.to_wide()) >> E::BITS)
}

/// Multiplies and adds unsigned numbers of 128 bits, and returns the high half.
///
/// - `a`, `b`: the factors.
/// - `c`: the number to add.
#[inline]
fn high_of_unsigned(a: u128, b: u128, c: u128) -> u128 {
    a.carrying_mul(b, c).1
}

/// Multiplies and adds signed numbers of 128 bits, and returns the high half.
///
/// - `a`, `b`: the factors.
/// - `c`: the number to add.
#[inline]
fn high_of_signed(a: i128, b: i128, c: i128) -> i128 {
    // As an unsigned number, a number less than zero is too large by 2^128. Thus the high
    // half is too large by the other factor, or by one for the number to add.
    let excess = (a & (b >> 127)).wrapping_add(b & (a >> 127)).wrapping_sub(c >> 127);
    (high_of_unsigned(a as u128, b as u128, c as u128) as i128).wrapping_sub(excess)
}

element! {
    u8: 16, u8, high_from_wide;
    i8: 16, u8, high_from_wide;
    u16: 8, u16, high_from_wide;
    i16: 8, u16, high_from_wide;
    u32: 4, u32, high_from_wide;
    i32: 4, u32, high_from_wide;
    u64: 2, u64, high_from_wide;
    i64: 2, u64, high_from_wide;
    u128: 1, u128, high_of_unsigned;
    i128: 1, u128, high_of_signed;
}

/// Implements [`Narrow`].
macro_rules! narrow {
    ($($type:ident => $wide:ident),* $(,)?) => {$(
        impl Narrow for $type {
            type Wide = $wide;

            #[inline(always)]
            fn to_wide(self) -> $wide {
                self.into()
            }

            #[inline(always)]
            fn from_wide(wide: $wide) -> Self {
                wide as Self
            }
        }
    )*};
}

narrow!(
    u8 => u16, u16 => u32, u32 => u64, u64 => u128,
    i8 => i16, i16 => i32, i32 => i64, i64 => i128,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_high_half_of_a_product() {
        assert_eq!(0xFF_u8.multiply_add_high(0xFF, 0xFF), 0xFF);
        assert_eq!((-128_i8).multiply_add_high(-128, 127), 64);
        assert_eq!((-1_i64).multiply_add_high(1, 0), -1);
        // The product of numbers of 128 bits agrees with the product of small numbers.
        for a in [0_i64, 1, -1, 5, -7, i64::MAX, i64::MIN] {
            for b in [0_i64, 1, -1, 3, -9, i64::MAX, i64::MIN] {
                for c in [0_i64, 1, -1, i64::MAX, i64::MIN] {
                    let exact = i128::from(a) * i128::from(b) + i128::from(c);
                    let sign = exact >> 127;
                    let [a, b, c] = [a, b, c].map(i128::from);
                    assert_eq!(a.multiply_add_high(b, c), sign, "{a} {b} {c}");
                }
            }
        }
        assert_eq!(i128::MIN.multiply_add_high(i128::MIN, 0), 1 << 126);
        assert_eq!(u128::MAX.multiply_add_high(u128::MAX, u128::MAX), u128::MAX);
    }

    #[test]
    fn averages_do_not_lose_the_carry() {
        assert_eq!(u8::MAX.average(u8::MAX), u8::MAX);
        assert_eq!(1_u128.average(2), 2);
        assert_eq!(i8::MIN.average(i8::MIN), i8::MIN);
        assert_eq!((-3_i16).average(-4), -3);
        assert_eq!((-1_i32).average(0), 0);
    }
}
