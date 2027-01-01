// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The modes of operation of a block cipher.

use crate::cipher::{Cipher, LONGEST_BLOCK};
use crate::field::multiply_by_x;
use crate::xor;

/// The number of blocks that the host processes at the same time, or more.
const GROUP: usize = 16 * LONGEST_BLOCK;

/// A mode of operation. It tells how a cipher processes a sequence of blocks.
///
/// All modes except [`Mode::Independent`] have a chaining value. It connects each block to
/// the blocks before it, and one call of [`Mode::apply`] to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The cipher processes each block alone (electronic codebook).
    Independent {
        /// True to decipher.
        decipher: bool,
    },
    /// Each block changes with the enciphered block before it (cipher block chaining).
    Chained {
        /// True to decipher.
        decipher: bool,
    },
    /// The enciphered data goes back into the cipher, which makes a key stream.
    CipherFeedback {
        /// True to decipher.
        decipher: bool,
        /// The number of bytes that each operation of the cipher processes. It is not
        /// zero, and not more than the length of a block.
        unit: usize,
    },
    /// The key stream goes back into the cipher.
    OutputFeedback,
    /// The chaining value becomes the authentication code of the data. The data does not
    /// change.
    Authenticate,
    /// The place of a block changes it (XEX with ciphertext stealing). Only the blocks
    /// before the stolen data use this mode.
    Tweaked {
        /// True to decipher.
        decipher: bool,
    },
    /// The data becomes pseudorandom numbers (ANSI X9.17).
    Random,
}

impl Mode {
    /// Returns the number of bytes that one operation processes. The data must be a
    /// multiple of this.
    ///
    /// - `block`: the number of bytes in a block of the cipher.
    pub fn unit(self, block: usize) -> usize {
        match self {
            Self::CipherFeedback { unit, .. } => unit,
            _ => block,
        }
    }

    /// Processes data.
    ///
    /// - `cipher`: the cipher with its key.
    /// - `chain`: the chaining value: one block. The function replaces it.
    ///   [`Mode::Independent`] does not use it.
    /// - `data`: the data, which the function replaces. The length is a multiple of
    ///   [`Mode::unit`].
    pub fn apply(self, cipher: &Cipher, chain: &mut [u8], data: &mut [u8]) {
        let block = cipher.block_length();
        debug_assert!(chain.len() == block || matches!(self, Self::Independent { .. }));
        debug_assert_eq!(data.len() % self.unit(block), 0);
        match self {
            Self::Independent { decipher: false } => cipher.encrypt(data),
            Self::Independent { decipher: true } => cipher.decrypt(data),
            Self::Chained { decipher: false } => {
                for data in data.chunks_exact_mut(block) {
                    xor(data, chain);
                    cipher.encrypt(data);
                    chain.copy_from_slice(data);
                }
            }
            Self::Chained { decipher: true } => {
                data.chunks_mut(GROUP).for_each(|group| decipher_chained(cipher, chain, group));
            }
            Self::CipherFeedback { decipher, unit } => {
                for data in data.chunks_exact_mut(unit) {
                    let mut next = [0; 2 * LONGEST_BLOCK];
                    next[..block].copy_from_slice(chain);
                    let (shifted, added) = next.split_at_mut(block);
                    if decipher {
                        added[..unit].copy_from_slice(data);
                    }
                    cipher.encrypt(shifted);
                    xor(data, shifted);
                    shifted.copy_from_slice(chain);
                    if !decipher {
                        added[..unit].copy_from_slice(data);
                    }
                    // The enciphered data goes into the chaining value from the right.
                    chain.copy_from_slice(&next[unit..][..block]);
                }
            }
            Self::OutputFeedback => {
                for data in data.chunks_exact_mut(block) {
                    cipher.encrypt(chain);
                    xor(data, chain);
                }
            }
            Self::Authenticate => {
                for data in data.chunks_exact(block) {
                    xor(chain, data);
                    cipher.encrypt(chain);
                }
            }
            Self::Tweaked { decipher } => {
                for group in data.chunks_mut(GROUP) {
                    apply_tweaked(cipher, decipher, chain, group);
                }
            }
            Self::Random => {
                for data in data.chunks_exact_mut(block) {
                    cipher.encrypt(data);
                    let mut time = [0; LONGEST_BLOCK];
                    time[..block].copy_from_slice(data);
                    xor(data, chain);
                    cipher.encrypt(data);
                    chain.copy_from_slice(data);
                    xor(chain, &time);
                    cipher.encrypt(chain);
                }
            }
        }
    }
}

/// Deciphers a group of chained blocks. They do not depend on the result of each other.
/// Thus the host can process them at the same time.
///
/// - `cipher`: the cipher with its key.
/// - `chain`: the chaining value.
/// - `data`: the blocks: not more than [`GROUP`] bytes.
fn decipher_chained(cipher: &Cipher, chain: &mut [u8], data: &mut [u8]) {
    let block = chain.len();
    let mut secret = [0; GROUP];
    let secret = &mut secret[..data.len()];
    secret.copy_from_slice(data);
    cipher.decrypt(data);
    let (first, others) = data.split_at_mut(block);
    xor(first, chain);
    xor(others, secret);
    chain.copy_from_slice(&secret[secret.len() - block..]);
}

/// Processes a group of blocks in the mode [`Mode::Tweaked`].
///
/// - `cipher`: the cipher with its key.
/// - `decipher`: true to decipher.
/// - `tweak`: the value that changes each block: 16 bytes.
/// - `data`: the blocks: not more than [`GROUP`] bytes.
fn apply_tweaked(cipher: &Cipher, decipher: bool, tweak: &mut [u8], data: &mut [u8]) {
    let (chain, _) = tweak.as_chunks_mut().0.split_first_mut().expect("the tweak has 16 bytes");
    let mut tweaks = [0; GROUP];
    let tweaks = &mut tweaks[..data.len()];
    for tweak in tweaks.as_chunks_mut().0 {
        *tweak = *chain;
        *chain = multiply_by_x(*chain);
    }
    xor(data, tweaks);
    if decipher {
        cipher.decrypt(data);
    } else {
        cipher.encrypt(data);
    }
    xor(data, tweaks);
}

impl Cipher {
    /// Completes an authentication code for data of any length (CMAC).
    ///
    /// - `chain`: the chaining value after the full blocks before the last block. The
    ///   function replaces it with the authentication code.
    /// - `last`: the last block. The function ignores the bits after the message.
    /// - `bits`: the number of message bits in the last block. It is not more than the
    ///   number of bits in a block.
    pub fn complete_authentication(&self, chain: &mut [u8], last: &[u8], bits: usize) {
        let block = self.block_length();
        let mut padded = [0; LONGEST_BLOCK];
        let padded = &mut padded[..block];
        padded.copy_from_slice(last);

        let mut subkey = [0; LONGEST_BLOCK];
        self.encrypt(&mut subkey[..block]);
        let mut subkey = double(&subkey[..block]);
        if bits < 8 * block {
            // A one bit and zeros follow the message.
            let byte = bits / 8;
            padded[byte] = padded[byte] & !(0xFF >> (bits % 8)) | 0x80 >> (bits % 8);
            padded[byte + 1..].fill(0);
            subkey = double(&subkey[..block]);
        }
        xor(chain, padded);
        xor(chain, &subkey);
        self.encrypt(chain);
    }
}

/// Multiplies a block by two in the field that CMAC uses. The first byte has the
/// highest powers.
///
/// - `block`: a block of 8 or 16 bytes.
fn double(block: &[u8]) -> [u8; LONGEST_BLOCK] {
    let polynomial = if block.len() == 8 { 0x1B } else { 0x87 };
    let mut result = [0; LONGEST_BLOCK];
    let mut carry = 0;
    for (result, byte) in result.iter_mut().zip(block).rev() {
        *result = byte << 1 | carry;
        carry = byte >> 7;
    }
    if carry != 0 {
        result[block.len() - 1] ^= polynomial;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cipher::Algorithm;

    /// The key and the first two blocks of the examples in NIST SP 800-38A.
    const KEY: u128 = 0x2B7E_1516_28AE_D2A6_ABF7_1588_09CF_4F3C;
    const CLEAR: [u128; 2] =
        [0x6BC1_BEE2_2E40_9F96_E93D_7E11_7393_172A, 0xAE2D_8A57_1E03_AC9C_9EB7_6FAC_45AF_8E51];
    /// The initial chaining value of the examples.
    const START: u128 = 0x0001_0203_0405_0607_0809_0A0B_0C0D_0E0F;

    /// Returns the bytes of a list of blocks.
    ///
    /// - `blocks`: the blocks.
    fn bytes(blocks: &[u128]) -> Vec<u8> {
        blocks.iter().flat_map(|block| block.to_be_bytes()).collect()
    }

    /// Makes the cipher of the examples.
    fn cipher() -> Cipher {
        Cipher::new(Algorithm::Aes128, &KEY.to_be_bytes())
    }

    #[test]
    fn modes_give_the_published_results() {
        let feedback = |decipher| Mode::CipherFeedback { decipher, unit: 16 };
        for (modes, secret) in [
            (
                [Mode::Independent { decipher: false }, Mode::Independent { decipher: true }],
                [
                    0x3AD7_7BB4_0D7A_3660_A89E_CAF3_2466_EF97_u128,
                    0xF5D3_D585_03B9_699D_E785_895A_96FD_BAAF,
                ],
            ),
            (
                [Mode::Chained { decipher: false }, Mode::Chained { decipher: true }],
                [
                    0x7649_ABAC_8119_B246_CEE9_8E9B_12E9_197D,
                    0x5086_CB9B_5072_19EE_95DB_113A_9176_78B2,
                ],
            ),
            (
                [feedback(false), feedback(true)],
                [
                    0x3B3F_D92E_B72D_AD20_3334_49F8_E83C_FB4A,
                    0xC8A6_4537_A0B3_A93F_CDE3_CDAD_9F1C_E58B,
                ],
            ),
            (
                [Mode::OutputFeedback; 2],
                [
                    0x3B3F_D92E_B72D_AD20_3334_49F8_E83C_FB4A,
                    0x7789_508D_1691_8F03_F53C_52DA_C54E_D825,
                ],
            ),
        ] {
            let mut data = bytes(&CLEAR);
            for (mode, expected) in modes.into_iter().zip([bytes(&secret), bytes(&CLEAR)]) {
                mode.apply(&cipher(), &mut START.to_be_bytes(), &mut data);
                assert_eq!(data, expected, "{mode:?}");
            }
        }
    }

    #[test]
    fn short_units_go_back_into_the_cipher() {
        // The example with units of 8 bits.
        let mut data = CLEAR[0].to_be_bytes()[..4].to_vec();
        let mut chain = START.to_be_bytes();
        Mode::CipherFeedback { decipher: false, unit: 1 }.apply(&cipher(), &mut chain, &mut data);
        assert_eq!(data, [0x3B, 0x79, 0x42, 0x4C]);
        assert_eq!(chain[10..], [0x0E, 0x0F, 0x3B, 0x79, 0x42, 0x4C]);
    }

    #[test]
    fn a_split_operation_gives_the_same_result() {
        let clear: Vec<u8> = (0..480_u32).map(|index| (index * 7) as u8).collect();
        let keys: Vec<u8> = (1..33).collect();
        for algorithm in [Algorithm::Tdea192, Algorithm::Aes256] {
            let cipher = Cipher::new(algorithm, &keys[..algorithm.key_length()]);
            let block = algorithm.block_length();
            for decipher in [false, true] {
                let mut modes = vec![
                    Mode::Independent { decipher },
                    Mode::Chained { decipher },
                    Mode::CipherFeedback { decipher, unit: 5 },
                    Mode::OutputFeedback,
                    Mode::Authenticate,
                    Mode::Random,
                ];
                if algorithm.is_aes() {
                    modes.push(Mode::Tweaked { decipher });
                }
                for mode in modes {
                    let (mut together, mut chain) = (clear.clone(), vec![9; block]);
                    mode.apply(&cipher, &mut chain, &mut together);
                    let (mut apart, mut chain_apart) = (clear.clone(), vec![9; block]);
                    for data in apart.chunks_exact_mut(mode.unit(block)) {
                        mode.apply(&cipher, &mut chain_apart, data);
                    }
                    assert_eq!((together, chain), (apart, chain_apart), "{algorithm:?} {mode:?}");
                }
            }
        }
    }

    #[test]
    fn authentication_codes_agree_with_rfc_4493() {
        for (length, code) in [
            (0, 0xBB1D_6929_E959_3728_7FA3_7D12_9B75_6746_u128),
            (16, 0x070A_16B4_6B4D_4144_F79B_DD9D_D04A_287C),
        ] {
            let mut chain = [0; 16];
            // The bytes after the message must have no effect.
            let last = if length == 0 { [0xFF; 16] } else { CLEAR[0].to_be_bytes() };
            cipher().complete_authentication(&mut chain, &last, 8 * length);
            assert_eq!(chain, code.to_be_bytes());
        }
        // The message with 40 bytes: two full blocks, and eight bytes.
        let mut data = bytes(&CLEAR);
        let mut chain = [0; 16];
        Mode::Authenticate.apply(&cipher(), &mut chain, &mut data);
        let last = 0x30C8_1C46_A35C_E411_0000_0000_0000_0000_u128.to_be_bytes();
        cipher().complete_authentication(&mut chain, &last, 64);
        assert_eq!(chain, 0xDFA6_6747_DE9A_E630_30CA_3261_1497_C827_u128.to_be_bytes());
    }

    #[test]
    fn a_tweak_agrees_with_ieee_1619() {
        // Vector 2 of IEEE 1619: the tweak is the enciphered number of the data unit.
        let tweak_key = Cipher::new(Algorithm::Aes128, &[0x22; 16]);
        let mut tweak = [0; 16];
        tweak[..5].fill(0x33);
        tweak_key.encrypt(&mut tweak);
        let cipher = Cipher::new(Algorithm::Aes128, &[0x11; 16]);
        let mut data = [0x44; 32];
        Mode::Tweaked { decipher: false }.apply(&cipher, &mut tweak, &mut data);
        let secret: [u128; 2] =
            [0xC454_185E_6A16_936E_3933_4038_ACEF_838B, 0xFB18_6FFF_7480_ADC4_2893_82EC_D6D3_94F0];
        assert_eq!(data.to_vec(), bytes(&secret));
    }
}
