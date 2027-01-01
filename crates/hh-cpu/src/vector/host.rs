// SPDX-License-Identifier: QPL-1.0

//! Operations for which the compiler does not select the best instruction of the host.
//!
//! Each operation has a portable version. If the host has a special instruction, the function
//! uses it. It examines the host when the program runs.

/// Multiplies two numbers, but does not move a carry from one bit to the next bit.
///
/// - `a`, `b`: the factors.
#[inline(always)]
pub fn carryless_multiply(a: u64, b: u64) -> u128 {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("pclmulqdq") {
        // SAFETY: The host has the instruction.
        return unsafe { x86_64::carryless_multiply(a, b) };
    }
    portable_carryless_multiply(a, b)
}

/// The version of [`carryless_multiply`] for all hosts. It uses four bits of `b` at a time.
///
/// - `a`, `b`: the factors.
fn portable_carryless_multiply(a: u64, b: u64) -> u128 {
    let a = u128::from(a);
    let mut products = [0; 16];
    for digit in 1..16 {
        // The product of a digit is the product of its high bits, and `a` for its low bit.
        products[digit] = products[digit / 2] << 1 ^ if digit % 2 == 1 { a } else { 0 };
    }
    (0..16).rev().fold(0, |sum, index| sum << 4 ^ products[(b >> (4 * index)) as usize % 16])
}

#[cfg(target_arch = "x86_64")]
mod x86_64 {
    use std::arch::x86_64::{_mm_clmulepi64_si128, _mm_set_epi64x, _mm_storeu_si128};

    /// Uses the instruction of the host. See [`carryless_multiply`](super::carryless_multiply).
    ///
    /// - `a`, `b`: the factors.
    #[target_feature(enable = "pclmulqdq")]
    #[inline]
    pub fn carryless_multiply(a: u64, b: u64) -> u128 {
        let product =
            _mm_clmulepi64_si128::<0>(_mm_set_epi64x(0, a as i64), _mm_set_epi64x(0, b as i64));
        let mut result = 0;
        // SAFETY: The result has the same size as the register.
        unsafe { _mm_storeu_si128((&raw mut result).cast(), product) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_versions_give_the_same_product() {
        assert_eq!(portable_carryless_multiply(0b11, 0b11), 0b101);
        assert_eq!(portable_carryless_multiply(u64::MAX, 1 << 63), u128::from(u64::MAX) << 63);
        let mut a = 0x0123_4567_89AB_CDEF_u64;
        for b in [0, 1, u64::MAX, 0xFEDC_BA98_7654_3210, 0x8000_0000_0000_0001] {
            a = a.rotate_left(13) ^ b;
            assert_eq!(carryless_multiply(a, b), portable_carryless_multiply(a, b));
        }
    }
}
