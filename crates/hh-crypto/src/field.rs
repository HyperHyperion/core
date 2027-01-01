// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Multiplication in the field with 2^128 elements.
//!
//! An element is a polynomial with 128 coefficients, which are one or zero. The polynomial
//! x^128 + x^7 + x^2 + x + 1 is equal to zero. The modes of operation put the coefficients
//! into 16 bytes in two different orders.

use ghash::GHash;
use ghash::universal_hash::UniversalHash;
use ghash::universal_hash::array::Array;

use crate::xor;

/// Adds blocks to the authentication code of the Galois counter mode. In this order of the
/// coefficients, the leftmost bit has the lowest power.
///
/// - `chain`: the chaining value, which the function replaces.
/// - `key`: the hash subkey.
/// - `data`: the blocks. The function can change them.
pub fn ghash(chain: &mut [u8; 16], key: &[u8; 16], data: &mut [u8]) {
    let (blocks, _) = data.as_chunks_mut();
    let Some(first) = blocks.first_mut() else { return };
    xor(first, chain);
    let mut hash = GHash::new(&Array(*key));
    hash.update(Array::cast_slice_from_core(blocks));
    *chain = hash.finalize().into();
}

/// Multiplies an element by x. In this order of the coefficients, the lowest power is in the
/// low bit of the first byte.
///
/// - `element`: the element.
#[inline(always)]
pub(crate) fn multiply_by_x(element: [u8; 16]) -> [u8; 16] {
    let value = u128::from_le_bytes(element);
    let carry = (value as i128 >> 127) as u128 & 0x87;
    (value << 1 ^ carry).to_le_bytes()
}

/// Multiplies two elements that have the order of [`multiply_by_x`].
///
/// - `a`, `b`: the elements.
fn multiply(a: [u8; 16], b: [u8; 16]) -> [u8; 16] {
    // The two orders differ only in the sequence of the bits in each byte.
    let mut product = [0; 16];
    ghash(&mut product, &a.map(u8::reverse_bits), &mut b.map(u8::reverse_bits));
    product.map(u8::reverse_bits)
}

/// Multiplies an element by a power of x. The element has the order of the mode
/// [`Tweaked`](crate::Mode::Tweaked). Thus the function calculates the tweak of a block from
/// the tweak of the first block.
///
/// - `element`: the element.
/// - `exponent`: the exponent: the number of the block.
pub fn multiply_by_power_of_x(element: [u8; 16], exponent: u128) -> [u8; 16] {
    let mut power = 1_u128.to_le_bytes();
    for bit in (0..u128::BITS - exponent.leading_zeros()).rev() {
        power = multiply(power, power);
        if exponent >> bit & 1 != 0 {
            power = multiply_by_x(power);
        }
    }
    multiply(element, power)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_authentication_code_agrees_with_the_gcm_standard() {
        // Test case 2: one block of data, and the block with the lengths.
        let key = 0x66E9_4BD4_EF8A_2C3B_884C_FA59_CA34_2B2E_u128.to_be_bytes();
        let blocks = [0x0388_DACE_60B6_A392_F328_C2B9_71B2_FE78_u128, 0x80];
        let mut data: Vec<u8> = blocks.iter().flat_map(|block| block.to_be_bytes()).collect();
        let mut chain = [0; 16];
        ghash(&mut chain, &key, &mut data);
        assert_eq!(chain, 0xF38C_BB1A_D692_23DC_C345_7AE5_B6B0_F885_u128.to_be_bytes());
    }

    #[test]
    fn a_power_is_a_repeated_multiplication() {
        let element = [0xA7; 16];
        let mut expected = element;
        for exponent in 0..300 {
            assert_eq!(multiply_by_power_of_x(element, exponent), expected, "{exponent}");
            expected = multiply_by_x(expected);
        }
        // The multiplicative group has 2^128 - 1 elements.
        assert_eq!(multiply_by_power_of_x(element, u128::MAX), element);
    }
}
