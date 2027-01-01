// SPDX-License-Identifier: QPL-1.0

//! The data encryption algorithm of FIPS 46-3, one time or three times.
//!
//! The crate `des` is a slow implementation. This module combines the substitution and the
//! permutation of a round into tables, and it does the initial and final permutations only
//! one time for the three operations of TDEA. It is four times faster or more.
//!
//! The standard gives the number 1 to the leftmost bit. The tables here use the same numbers.

/// The bits of the key in the two halves of the key register (permuted choice 1).
const KEY_BITS: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];

/// The bits of the key register in the key of a round (permuted choice 2). Each line of six
/// bits is for one substitution box.
const ROUND_KEY_BITS: [[u8; 6]; 8] = [
    [14, 17, 11, 24, 1, 5],
    [3, 28, 15, 6, 21, 10],
    [23, 19, 12, 4, 26, 8],
    [16, 7, 27, 20, 13, 2],
    [41, 52, 31, 37, 47, 55],
    [30, 40, 51, 45, 33, 48],
    [44, 49, 39, 56, 34, 53],
    [46, 42, 50, 36, 29, 32],
];

/// The number of bits by which the halves of the key register rotate before each round.
const ROTATIONS: [u32; ROUNDS] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

/// The bits after the substitution that make the result of a round (permutation P).
const ROUND_BITS: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];

/// The substitution boxes: four rows of 16 digits each.
const BOXES: [[u64; 4]; 8] = [
    [0xE4D1_2FB8_3A6C_5907, 0x0F74_E2D1_A6CB_9538, 0x41E8_D62B_FC97_3A50, 0xFC82_4917_5B3E_A06D],
    [0xF18E_6B34_972D_C05A, 0x3D47_F28E_C01A_69B5, 0x0E7B_A4D1_58C6_932F, 0xD8A1_3F42_B67C_05E9],
    [0xA09E_63F5_1DC7_B428, 0xD709_346A_285E_CBF1, 0xD649_8F30_B12C_5AE7, 0x1AD0_6987_4FE3_B52C],
    [0x7DE3_069A_1285_BC4F, 0xD8B5_6F03_472C_1AE9, 0xA690_CB7D_F13E_5284, 0x3F06_A1D8_945B_C72E],
    [0x2C41_7AB6_853F_D0E9, 0xEB2C_47D1_50FA_3986, 0x421B_AD78_F9C5_630E, 0xB8C7_1E2D_6F09_A453],
    [0xC1AF_9268_0D34_E75B, 0xAF42_7C95_61DE_0B38, 0x9EF5_28C3_704A_1DB6, 0x432C_95FA_BE17_608D],
    [0x4B2E_F08D_3C97_5A61, 0xD0B7_491A_E35C_2F86, 0x14BD_C37E_AF68_0592, 0x6BD8_14A7_950F_E23C],
    [0xD284_6FB1_A93E_50C7, 0x1FD8_A374_C56B_0E92, 0x7B41_9CE2_06AD_F358, 0x21E7_4A8D_FC90_356B],
];

/// The number of rounds.
const ROUNDS: usize = 16;

/// The result of each substitution box after the permutation of the round.
static ROUND_TABLES: [[u32; 64]; 8] = round_tables();

/// Makes [`ROUND_TABLES`].
const fn round_tables() -> [[u32; 64]; 8] {
    let mut tables = [[0; 64]; 8];
    let mut number = 0;
    while number < 8 {
        let mut input = 0;
        while input < 64 {
            // The outer two bits select the row, and the other bits select the digit.
            let row = input >> 4 & 2 | input & 1;
            let digit = BOXES[number][row] >> (60 - 4 * (input >> 1 & 15)) & 15;
            let substituted = (digit as u32) << (28 - 4 * number);
            let mut bit = 0;
            while bit < 32 {
                let moved = substituted >> (32 - ROUND_BITS[bit] as u32) & 1;
                tables[number][input] |= moved << (31 - bit);
                bit += 1;
            }
            input += 1;
        }
        number += 1;
    }
    tables
}

/// A table that moves the bits of a number. The index is a group of seven bits. The result for
/// the number is the combination of the results for the eight groups.
type Permutation = [[u64; 128]; 8];

/// Moves the bits of a key to the key register.
static KEY_TABLE: Permutation = key_table();
/// Moves the bits of the key register to a round key.
static ROUND_KEY_TABLE: Permutation = round_key_table();

/// Adds one bit to a permutation.
///
/// - `table`: the table.
/// - `group`, `place`: the number of the group, and the number of the bit in the group. The
///   leftmost group and the leftmost bit have the number zero.
/// - `result`: the result for the bit.
const fn add_bit(table: &mut Permutation, group: usize, place: usize, result: u64) {
    let mut index = 0;
    while index < 128 {
        if index >> (6 - place) & 1 != 0 {
            table[group][index] |= result;
        }
        index += 1;
    }
}

/// Makes [`KEY_TABLE`]. A group is a byte of the key without its low bit.
const fn key_table() -> Permutation {
    let mut table = [[0; 128]; 8];
    let mut number = 0;
    while number < 56 {
        let bit = KEY_BITS[number] as usize - 1;
        add_bit(&mut table, bit / 8, bit % 8, 1 << (55 - number));
        number += 1;
    }
    table
}

/// Makes [`ROUND_KEY_TABLE`].
const fn round_key_table() -> Permutation {
    // The boxes that get the bytes of the round key, from left to right.
    const BOXES: [usize; 8] = [2, 4, 6, 8, 3, 5, 7, 1];
    let mut table = [[0; 128]; 8];
    let mut number = 0;
    while number < 48 {
        let (byte, place) = (number / 6, number % 6);
        let bit = ROUND_KEY_BITS[BOXES[byte] - 1][place] as usize - 1;
        add_bit(&mut table, bit / 7, bit % 7, 1 << (61 - 8 * byte - place));
        number += 1;
    }
    table
}

/// The key of one round. Each byte contains the six bits for one substitution box. The first
/// word is for the boxes 2, 4, 6 and 8, and the second word for 3, 5, 7 and 1.
type RoundKey = [u32; 2];

/// The round keys of one operation.
type Schedule = [RoundKey; ROUNDS];

/// Calculates the round keys.
///
/// - `key`: the key. The function ignores the low bit of each byte.
fn schedule(key: [u8; 8]) -> Schedule {
    const HALF: u64 = (1 << 28) - 1;
    let mut register = (0..8).fold(0, |bits, n| bits | KEY_TABLE[n][usize::from(key[n] >> 1)]);
    ROTATIONS.map(|count| {
        let rotate = |half: u64| (half << count | half >> (28 - count)) & HALF;
        register = rotate(register >> 28) << 28 | rotate(register & HALF);
        let bits = (0..8).fold(0, |bits, group| {
            bits | ROUND_KEY_TABLE[group][(register >> (49 - 7 * group)) as usize & 127]
        });
        [(bits >> 32) as u32, bits as u32]
    })
}

/// Halves of blocks that the CPU processes at the same time. Each round waits for the result of
/// the round before it, but the host can look up the table elements of other blocks then.
type Halves<const BLOCKS: usize> = [u32; BLOCKS];

/// The number of independent blocks that the CPU processes at the same time. More blocks need
/// more registers than most hosts have.
const GROUP: usize = 4;

/// Exchanges bits of two words.
///
/// - `a`, `b`: the words. Each has one element for each block.
/// - `shift`: the distance from the bits in `b` to the bits in `a`.
/// - `mask`: the bits of `b`.
#[inline(always)]
fn exchange<const N: usize>(a: &mut Halves<N>, b: &mut Halves<N>, shift: u32, mask: u32) {
    for (a, b) in a.iter_mut().zip(b) {
        let difference = (*a >> shift ^ *b) & mask;
        *b ^= difference;
        *a ^= difference << shift;
    }
}

/// Does the 16 rounds of one operation.
///
/// - `left`, `right`: the halves of the blocks after the initial permutation.
/// - `keys`: the round keys in their sequence.
#[inline(always)]
fn rounds<'a, const N: usize>(
    left: &mut Halves<N>,
    right: &mut Halves<N>,
    keys: impl Iterator<Item = &'a RoundKey>,
) {
    let table = |number: usize, bits: u32| ROUND_TABLES[number - 1][bits as usize & 63];
    for key in keys {
        for (left, right) in left.iter_mut().zip(right.iter_mut()) {
            let (even, odd) = (right.rotate_left(1) ^ key[0], right.rotate_left(5) ^ key[1]);
            let result = table(2, even >> 24) ^ table(4, even >> 16) ^ table(6, even >> 8);
            let result = result ^ table(8, even) ^ table(3, odd >> 24) ^ table(5, odd >> 16);
            let result = result ^ table(7, odd >> 8) ^ table(1, odd);
            (*left, *right) = (*right, *left ^ result);
        }
    }
    // The last round does not exchange the halves.
    std::mem::swap(left, right);
}

/// The algorithm with its key. TDEA enciphers with the first key, deciphers with the second
/// key and enciphers with the third key.
///
/// - `COUNT`: 1 for DEA, or 3 for TDEA.
#[derive(Clone)]
pub struct Dea<const COUNT: usize> {
    schedules: [Schedule; COUNT],
}

impl<const COUNT: usize> Dea<COUNT> {
    /// Calculates the round keys.
    ///
    /// - `key`: one key of 8 bytes for DEA. For TDEA, two or three such keys. The first key is
    ///   also the third key if there are only two.
    pub fn new(key: &[u8]) -> Self {
        let (keys, _) = key.as_chunks();
        Self { schedules: std::array::from_fn(|index| schedule(keys[index % keys.len()])) }
    }

    /// Enciphers or deciphers blocks at the same time.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    /// - `decipher`: true to decipher.
    #[inline(always)]
    fn apply_group<const N: usize>(&self, blocks: &mut [[u8; 8]; N], decipher: bool) {
        let values = blocks.map(u64::from_be_bytes);
        let mut left = values.map(|value| (value >> 32) as u32);
        let mut right = values.map(|value| value as u32);
        // The initial permutation.
        exchange(&mut left, &mut right, 4, 0x0F0F_0F0F);
        exchange(&mut left, &mut right, 16, 0x0000_FFFF);
        exchange(&mut right, &mut left, 2, 0x3333_3333);
        exchange(&mut right, &mut left, 8, 0x00FF_00FF);
        exchange(&mut left, &mut right, 1, 0x5555_5555);

        for number in 0..COUNT {
            let schedule = &self.schedules[if decipher { COUNT - 1 - number } else { number }];
            if decipher == (number % 2 == 0) {
                rounds(&mut left, &mut right, schedule.iter().rev());
            } else {
                rounds(&mut left, &mut right, schedule.iter());
            }
        }

        // The final permutation is the opposite of the initial permutation.
        exchange(&mut left, &mut right, 1, 0x5555_5555);
        exchange(&mut right, &mut left, 8, 0x00FF_00FF);
        exchange(&mut right, &mut left, 2, 0x3333_3333);
        exchange(&mut left, &mut right, 16, 0x0000_FFFF);
        exchange(&mut left, &mut right, 4, 0x0F0F_0F0F);
        for (block, (left, right)) in blocks.iter_mut().zip(left.into_iter().zip(right)) {
            *block = (u64::from(left) << 32 | u64::from(right)).to_be_bytes();
        }
    }

    /// Enciphers or deciphers blocks independently of each other.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    /// - `decipher`: true to decipher.
    fn apply(&self, blocks: &mut [u8], decipher: bool) {
        let (groups, others) = blocks.as_chunks_mut().0.as_chunks_mut::<GROUP>();
        groups.iter_mut().for_each(|group| self.apply_group(group, decipher));
        others.as_chunks_mut::<1>().0.iter_mut().for_each(|one| self.apply_group(one, decipher));
    }

    /// Enciphers blocks independently of each other.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    pub fn encrypt(&self, blocks: &mut [u8]) {
        self.apply(blocks, false);
    }

    /// Deciphers blocks independently of each other.
    ///
    /// - `blocks`: the blocks, which the function replaces.
    pub fn decrypt(&self, blocks: &mut [u8]) {
        self.apply(blocks, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use des::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};

    /// Compares this module with the crate `des` for many keys and blocks.
    ///
    /// - `C`: the cipher from the crate.
    /// - `length`: the number of bytes in the key.
    fn compare<C, const COUNT: usize>(length: usize)
    where
        C: KeyInit + BlockCipherEncrypt<BlockSize = des::cipher::consts::U8> + BlockCipherDecrypt,
    {
        // A simple generator of numbers for the test.
        let mut state = 1_u64;
        let mut next = || {
            state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
            (state ^ state >> 29).to_be_bytes()
        };
        for _ in 0..2_000 {
            let key = [next(), next(), next()].concat();
            let (ours, other) = (
                Dea::<COUNT>::new(&key[..length]),
                C::new_from_slice(&key[..length]).expect("the key has the correct length"),
            );
            let clear: [_; GROUP + 1] = std::array::from_fn(|_| next());
            let (mut blocks, mut expected) = (clear.concat(), clear.map(Array));
            ours.encrypt(&mut blocks);
            other.encrypt_blocks(&mut expected);
            assert_eq!(blocks, expected.map(|block| block.0).concat());
            ours.decrypt(&mut blocks);
            assert_eq!(blocks, clear.concat());
        }
    }

    #[test]
    fn results_agree_with_a_different_implementation() {
        compare::<des::Des, 1>(8);
        compare::<des::TdesEde2, 3>(16);
        compare::<des::TdesEde3, 3>(24);
    }
}
