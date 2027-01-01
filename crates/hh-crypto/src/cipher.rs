// SPDX-License-Identifier: QPL-1.0

//! The block ciphers: DEA, TDEA and AES.

use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256};

use crate::dea::Dea;

/// The length of the longest block.
pub const LONGEST_BLOCK: usize = 16;
/// The length of the longest key.
pub const LONGEST_KEY: usize = 32;

/// A block cipher and the length of its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    /// The data encryption algorithm with one key.
    Dea,
    /// The data encryption algorithm three times, with two keys.
    Tdea128,
    /// The data encryption algorithm three times, with three keys.
    Tdea192,
    /// The advanced encryption standard with a key of 128 bits.
    Aes128,
    /// The advanced encryption standard with a key of 192 bits.
    Aes192,
    /// The advanced encryption standard with a key of 256 bits.
    Aes256,
}

impl Algorithm {
    /// Returns the number of bytes in a key.
    pub const fn key_length(self) -> usize {
        match self {
            Self::Dea => 8,
            Self::Tdea128 | Self::Aes128 => 16,
            Self::Tdea192 | Self::Aes192 => 24,
            Self::Aes256 => 32,
        }
    }

    /// Returns the number of bytes in a block.
    pub const fn block_length(self) -> usize {
        if self.is_aes() { 16 } else { 8 }
    }

    /// Returns true for the advanced encryption standard.
    pub const fn is_aes(self) -> bool {
        matches!(self, Self::Aes128 | Self::Aes192 | Self::Aes256)
    }
}

/// A block cipher with its key.
#[derive(Clone)]
pub enum Cipher {
    /// See [`Algorithm::Dea`].
    Dea(Dea<1>),
    /// See [`Algorithm::Tdea128`] and [`Algorithm::Tdea192`].
    Tdea(Dea<3>),
    /// See [`Algorithm::Aes128`].
    Aes128(Aes128),
    /// See [`Algorithm::Aes192`].
    Aes192(Aes192),
    /// See [`Algorithm::Aes256`].
    Aes256(Aes256),
}

/// Makes an AES cipher.
///
/// - `key`: the key. It must have the length that the cipher needs.
fn aes<C: KeyInit>(key: &[u8]) -> C {
    C::new_from_slice(key).expect("the key has the length for the algorithm")
}

impl Cipher {
    /// Makes a cipher.
    ///
    /// - `algorithm`: the algorithm.
    /// - `key`: the key, with a length of [`Algorithm::key_length`].
    pub fn new(algorithm: Algorithm, key: &[u8]) -> Self {
        match algorithm {
            Algorithm::Dea => Self::Dea(Dea::new(key)),
            Algorithm::Tdea128 | Algorithm::Tdea192 => Self::Tdea(Dea::new(key)),
            Algorithm::Aes128 => Self::Aes128(aes(key)),
            Algorithm::Aes192 => Self::Aes192(aes(key)),
            Algorithm::Aes256 => Self::Aes256(aes(key)),
        }
    }

    /// Returns the number of bytes in a block.
    pub fn block_length(&self) -> usize {
        match self {
            Self::Dea(_) | Self::Tdea(_) => 8,
            Self::Aes128(_) | Self::Aes192(_) | Self::Aes256(_) => 16,
        }
    }

    /// Enciphers blocks independently of each other.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    #[inline]
    pub fn encrypt(&self, blocks: &mut [u8]) {
        match self {
            Self::Dea(cipher) => cipher.encrypt(blocks),
            Self::Tdea(cipher) => cipher.encrypt(blocks),
            Self::Aes128(cipher) => cipher.encrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
            Self::Aes192(cipher) => cipher.encrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
            Self::Aes256(cipher) => cipher.encrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
        }
    }

    /// Deciphers blocks independently of each other.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    #[inline]
    pub fn decrypt(&self, blocks: &mut [u8]) {
        match self {
            Self::Dea(cipher) => cipher.decrypt(blocks),
            Self::Tdea(cipher) => cipher.decrypt(blocks),
            Self::Aes128(cipher) => cipher.decrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
            Self::Aes192(cipher) => cipher.decrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
            Self::Aes256(cipher) => cipher.decrypt_blocks(Array::slice_as_chunks_mut(blocks).0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Examines a known block in the two directions.
    ///
    /// - `algorithm`: the algorithm.
    /// - `key`, `clear`, `secret`: the key, and a block before and after the cipher.
    fn examine(algorithm: Algorithm, key: &[u8], clear: &[u8], secret: &[u8]) {
        let cipher = Cipher::new(algorithm, key);
        assert_eq!(cipher.block_length(), algorithm.block_length());
        let mut block = clear.to_vec();
        cipher.encrypt(&mut block);
        assert_eq!(block, secret, "{algorithm:?}");
        cipher.decrypt(&mut block);
        assert_eq!(block, clear, "{algorithm:?}");
    }

    #[test]
    fn ciphers_give_the_published_results() {
        let key: [u8; 32] = std::array::from_fn(|index| index as u8);
        let clear: [u8; 16] = std::array::from_fn(|index| index as u8 * 0x11);
        // The examples in FIPS 197.
        for (algorithm, secret) in [
            (Algorithm::Aes128, 0x69C4_E0D8_6A7B_0430_D8CD_B780_70B4_C55A_u128),
            (Algorithm::Aes192, 0xDDA9_7CA4_864C_DFE0_6EAF_70A0_EC0D_7191),
            (Algorithm::Aes256, 0x8EA2_B7CA_5167_45BF_EAFC_4990_4B49_6089),
        ] {
            examine(algorithm, &key[..algorithm.key_length()], &clear, &secret.to_be_bytes());
        }

        // Three equal keys give the result of one key.
        let key = 0x1334_5779_9BBC_DFF1_u64.to_be_bytes().repeat(3);
        let clear = 0x0123_4567_89AB_CDEF_u64.to_be_bytes();
        let secret = 0x85E8_1354_0F0A_B405_u64.to_be_bytes();
        for algorithm in [Algorithm::Dea, Algorithm::Tdea128, Algorithm::Tdea192] {
            examine(algorithm, &key[..algorithm.key_length()], &clear, &secret);
        }
    }
}
