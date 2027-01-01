// SPDX-License-Identifier: QPL-1.0

//! Random numbers.
//!
//! Hyperion does not calculate the pseudorandom numbers of the SHA-512 generator. It gives
//! random numbers of the host instead. This module uses the algorithm `Hash_DRBG` of NIST
//! SP 800-90A, as the architecture specifies.

use sha2::Sha512;
use sha2::digest::{Digest, Update};

/// The number of bytes in a value of the generator: 888 bits.
pub const GENERATOR_STATE: usize = 111;
/// The number of bytes that the generator makes in one operation.
pub const GENERATOR_BLOCK: usize = 64;

/// Fills a buffer with random bytes of the host.
///
/// - `buffer`: the buffer.
pub fn fill_random(buffer: &mut [u8]) {
    getrandom::fill(buffer).expect("the host supplies random numbers");
}

/// A value of the generator. The first byte is the high byte of the number.
type State = [u8; GENERATOR_STATE];

/// A generator of pseudorandom numbers that uses SHA-512.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generator {
    /// The value that changes after each request.
    pub value: State,
    /// The constant that changes only with a new seed.
    pub constant: State,
}

impl Generator {
    /// Makes a generator.
    ///
    /// - `seed`: the entropy input, the nonce and the personalization string.
    pub fn new(seed: &[u8]) -> Self {
        Self::from_seed(&[seed])
    }

    /// Gives a new seed to the generator.
    ///
    /// - `seed`: the entropy input and the additional input.
    pub fn reseed(&mut self, seed: &[u8]) {
        *self = Self::from_seed(&[&[1], &self.value, seed]);
    }

    /// Makes a generator.
    ///
    /// - `seed`: the parts of the seed material.
    fn from_seed(seed: &[&[u8]]) -> Self {
        let value = derive(seed);
        Self { constant: derive(&[&[0], &value]), value }
    }

    /// Returns one block of the result.
    ///
    /// - `number`: the number of the block in the request.
    pub fn block(&self, number: u64) -> [u8; GENERATOR_BLOCK] {
        let mut value = self.value;
        add(&mut value, &number.to_be_bytes());
        Sha512::digest(value).into()
    }

    /// Changes the value after a request. Thus nobody can calculate the last result from
    /// the generator.
    ///
    /// - `requests`: the number of requests since the seed, and this request.
    pub fn advance(&mut self, requests: u32) {
        let hash = Sha512::new().chain([3]).chain(self.value).finalize();
        add(&mut self.value, &hash);
        add(&mut self.value, &self.constant);
        add(&mut self.value, &requests.to_be_bytes());
    }
}

/// Calculates 888 bits from bytes of any length. The standard calls this `Hash_df`.
///
/// - `input`: the parts of the input.
fn derive(input: &[&[u8]]) -> State {
    let mut result = [0; GENERATOR_STATE];
    for (counter, part) in (1_u8..).zip(result.chunks_mut(GENERATOR_BLOCK)) {
        let bits = 8 * GENERATOR_STATE as u32;
        let start = Sha512::new().chain([counter]).chain(bits.to_be_bytes());
        let hash = input.iter().fold(start, |hash, input| hash.chain(input)).finalize();
        part.copy_from_slice(&hash[..part.len()]);
    }
    result
}

/// Adds a number to a value, and ignores the carry out of the high byte.
///
/// - `value`: the value.
/// - `addend`: the number. It is not longer than the value.
fn add(value: &mut State, addend: &[u8]) {
    let mut carry = 0;
    let addend = addend.iter().rev().chain(std::iter::repeat(&0));
    for (byte, addend) in value.iter_mut().rev().zip(addend) {
        let sum = u16::from(*byte) + u16::from(*addend) + carry;
        *byte = sum as u8;
        carry = sum >> 8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_go_through_the_full_value() {
        let mut value = [0xFF; GENERATOR_STATE];
        add(&mut value, &[2]);
        assert_eq!(value, std::array::from_fn(|index| u8::from(index == GENERATOR_STATE - 1)));
    }

    #[test]
    fn the_generator_gives_the_known_answer() {
        // The known answer that Hyperion contains for this instruction.
        let seed: [u128; 4] = [
            0x3295_117F_0237_1270_105A_3783_CFE0_BF5A,
            0xC140_8E6C_EAC5_AEEB_D6D8_14BC_827D_C04D,
            0x21A1_E480_E3D5_F2E3_7831_9ADE_9BDD_DA4C,
            0x2E93_B74E_348D_5EE3_2ED4_6A1A_E625_66E0,
        ];
        let seed: Vec<u8> = seed.iter().flat_map(|block| block.to_be_bytes()).collect();
        let mut generator = Generator::new(&seed);
        assert_eq!(generator.value[..4], [0x41, 0xF5, 0x9E, 0xD5]);
        assert_eq!(generator.constant[..4], [0x4B, 0xF2, 0x22, 0x39]);
        assert_eq!(generator.block(0)[..4], [0xF1, 0xDF, 0xE8, 0x33]);
        generator.advance(1);
        assert_eq!(generator.value[..4], [0x8D, 0xE7, 0xC1, 0x0F]);
        assert_eq!(generator.value[107..], [0xFF, 0xB8, 0x74, 0x6E]);
    }

    #[test]
    fn a_new_seed_depends_on_the_value() {
        let (mut first, mut second) = (Generator::new(b"one"), Generator::new(b"two"));
        assert_ne!(first.block(0), first.block(1));
        first.reseed(b"three");
        second.reseed(b"three");
        assert_ne!(first, second);
    }

    #[test]
    fn random_numbers_are_different() {
        let mut numbers = [[0; 16]; 2];
        numbers.iter_mut().for_each(|number| fill_random(number));
        assert_ne!(numbers[0], numbers[1]);
    }
}
