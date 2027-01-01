// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// CRYPTO.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) Copyright "Fish" (David B. Trout), 2018-2019
// Translated to Rust from dyncrypt.c and crypto.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The protection of keys. A program can use a protected key, but cannot read it.

use std::fmt;

use crate::cipher::{Algorithm, Cipher};
use crate::generator::fill_random;
use crate::xor;

/// The number of bytes that identify the machine in a verification pattern.
pub const IDENTIFICATION: usize = 17;
/// The length of the longest verification pattern.
pub const LONGEST_PATTERN: usize = 32;

/// The keys that protect other keys, and their verification patterns. Each clear reset makes
/// new keys. Thus a protected key from before the reset is not correct after it.
pub struct WrappingKeys {
    aes: Cipher,
    dea: Cipher,
    /// The AES functions use the full pattern, and the DEA functions the first 24 bytes.
    pattern: [u8; LONGEST_PATTERN],
}

impl fmt::Debug for WrappingKeys {
    /// Writes the name of the type. The keys must not go into a log.
    ///
    /// - `f`: the formatter.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WrappingKeys").finish_non_exhaustive()
    }
}

impl WrappingKeys {
    /// Makes random keys.
    ///
    /// - `identification`: bytes that identify the machine. The program can see them. Random
    ///   bytes follow them in the verification patterns.
    pub fn new(identification: &[u8; IDENTIFICATION]) -> Self {
        let (mut aes, mut dea) = ([0; 32], [0; 24]);
        let mut pattern = [0; LONGEST_PATTERN];
        fill_random(&mut aes);
        fill_random(&mut dea);
        fill_random(&mut pattern);
        pattern[..IDENTIFICATION].copy_from_slice(identification);
        Self {
            aes: Cipher::new(Algorithm::Aes256, &aes),
            dea: Cipher::new(Algorithm::Tdea192, &dea),
            pattern,
        }
    }

    /// Returns the length of the verification pattern.
    ///
    /// - `algorithm`: the algorithm that uses the protected key.
    pub const fn pattern_length(algorithm: Algorithm) -> usize {
        if algorithm.is_aes() { 32 } else { 24 }
    }

    /// Returns the verification pattern. It tells which wrapping key protects a key.
    ///
    /// - `algorithm`: the algorithm that uses the protected key.
    pub fn pattern(&self, algorithm: Algorithm) -> &[u8] {
        &self.pattern[..Self::pattern_length(algorithm)]
    }

    /// Protects a key.
    ///
    /// - `algorithm`: the algorithm that uses the key.
    /// - `key`: the key, which the function replaces.
    pub fn wrap(&self, algorithm: Algorithm, key: &mut [u8]) {
        if !algorithm.is_aes() {
            let mut chain = [0; 8];
            for block in key.as_chunks_mut::<8>().0 {
                xor(block, &chain);
                self.dea.encrypt(block);
                self.dea.decrypt(block);
                self.dea.encrypt(block);
                chain.copy_from_slice(block);
            }
            return;
        }
        self.aes.encrypt(&mut key[..16]);
        let (first, last) = key.split_at_mut(16);
        xor(last, first);
        if last.len() == 8 {
            // The second block contains the end of the first block instead of padding.
            key[8..].rotate_left(8);
            self.aes.encrypt(&mut key[8..]);
        } else {
            self.aes.encrypt(last);
        }
    }

    /// Removes the protection of a key.
    ///
    /// - `algorithm`: the algorithm that uses the key.
    /// - `key`: the protected key, which the function replaces.
    pub fn unwrap(&self, algorithm: Algorithm, key: &mut [u8]) {
        if !algorithm.is_aes() {
            let mut chain = [0; 8];
            for block in key.as_chunks_mut::<8>().0 {
                let next = *block;
                self.dea.decrypt(block);
                self.dea.encrypt(block);
                self.dea.decrypt(block);
                xor(block, &chain);
                chain = next;
            }
            return;
        }
        if key.len() == 24 {
            self.aes.decrypt(&mut key[8..]);
            key[8..].rotate_right(8);
        } else {
            self.aes.decrypt(&mut key[16..]);
        }
        let (first, last) = key.split_at_mut(16);
        xor(last, first);
        self.aes.decrypt(first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_cannot_read_a_protected_key() {
        let keys = WrappingKeys::new(&[7; IDENTIFICATION]);
        let clear: Vec<u8> = (100..132).collect();
        for algorithm in [
            Algorithm::Dea,
            Algorithm::Tdea128,
            Algorithm::Tdea192,
            Algorithm::Aes128,
            Algorithm::Aes192,
            Algorithm::Aes256,
        ] {
            let clear = &clear[..algorithm.key_length()];
            let mut key = clear.to_vec();
            keys.wrap(algorithm, &mut key);
            assert!(key.iter().zip(clear).filter(|(a, b)| a == b).count() < 4, "{algorithm:?}");
            keys.unwrap(algorithm, &mut key);
            assert_eq!(key, clear, "{algorithm:?}");
        }
        assert_eq!(keys.pattern(Algorithm::Dea).len(), 24);
        assert_eq!(keys.pattern(Algorithm::Aes128)[..IDENTIFICATION], [7; IDENTIFICATION]);
        let other = WrappingKeys::new(&[7; IDENTIFICATION]);
        assert_ne!(keys.pattern(Algorithm::Aes128), other.pattern(Algorithm::Aes128));
    }
}
