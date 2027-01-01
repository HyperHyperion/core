// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The message digests of the secure hash standard.

use sha1::block_api::compress;
use sha2::block_api::{compress256, compress512};

/// The length of the longest chaining value.
pub const LONGEST_STATE: usize = 64;
/// The length of the longest block.
pub const LONGEST_DIGEST_BLOCK: usize = 128;

/// An algorithm that makes a message digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Digest {
    /// SHA-1.
    Sha1,
    /// SHA-256.
    Sha256,
    /// SHA-512.
    Sha512,
}

/// Processes blocks with a chaining value that is an array of words.
///
/// - `word`: the type of the words.
/// - `compress`: the function that processes the blocks.
/// - `state`: the bytes of the chaining value.
/// - `blocks`: the blocks.
macro_rules! process {
    ($word:ty, $compress:ident, $state:ident, $blocks:ident) => {{
        let (bytes, _) = $state.as_chunks_mut();
        let mut words = std::array::from_fn(|index| <$word>::from_be_bytes(bytes[index]));
        $compress(&mut words, $blocks.as_chunks().0);
        for (bytes, word) in bytes.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }};
}

impl Digest {
    /// Returns the number of bytes in the chaining value. This is also the length of the
    /// message digest.
    pub const fn state_length(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha512 => 64,
        }
    }

    /// Returns the number of bytes in a block.
    pub const fn block_length(self) -> usize {
        match self {
            Self::Sha1 | Self::Sha256 => 64,
            Self::Sha512 => 128,
        }
    }

    /// Returns the number of bytes in the message length, which is at the end of the last
    /// block.
    pub const fn count_length(self) -> usize {
        self.block_length() / 8
    }

    /// Processes full blocks.
    ///
    /// - `state`: the chaining value, which the function replaces.
    /// - `blocks`: the blocks.
    pub fn process(self, state: &mut [u8], blocks: &[u8]) {
        debug_assert_eq!(state.len(), self.state_length());
        match self {
            Self::Sha1 => process!(u32, compress, state, blocks),
            Self::Sha256 => process!(u32, compress256, state, blocks),
            Self::Sha512 => process!(u64, compress512, state, blocks),
        }
    }

    /// Processes the end of a message. The chaining value becomes the message digest.
    ///
    /// - `state`: the chaining value.
    /// - `end`: the bytes after the last full block. They are less than a block.
    /// - `count`: the number of bits in the message, as [`Digest::count_length`] bytes.
    pub fn complete(self, state: &mut [u8], end: &[u8], count: &[u8]) {
        let block = self.block_length();
        // A one bit, zeros and the number of bits follow the message. This needs one more
        // block if they do not go into the block with the end.
        let length = (end.len() + 1 + self.count_length()).next_multiple_of(block);
        let mut padded = [0; 2 * LONGEST_DIGEST_BLOCK];
        padded[..end.len()].copy_from_slice(end);
        padded[end.len()] = 0x80;
        padded[length - self.count_length()..length].copy_from_slice(count);
        self.process(state, &padded[..length]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns bytes as hexadecimal digits.
    ///
    /// - `bytes`: the bytes.
    fn digits(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Returns the bytes of an initial chaining value.
    ///
    /// - `words`: the words of the value.
    fn start(words: &[u64]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    #[test]
    fn digests_give_the_published_results() {
        let sha1: Vec<u8> = [0x6745_2301_u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0]
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect();
        let sha256 = start(&[
            0x6A09_E667_BB67_AE85,
            0x3C6E_F372_A54F_F53A,
            0x510E_527F_9B05_688C,
            0x1F83_D9AB_5BE0_CD19,
        ]);
        let sha512 = start(&[
            0x6A09_E667_F3BC_C908,
            0xBB67_AE85_84CA_A73B,
            0x3C6E_F372_FE94_F82B,
            0xA54F_F53A_5F1D_36F1,
            0x510E_527F_ADE6_82D1,
            0x9B05_688C_2B3E_6C1F,
            0x1F83_D9AB_FB41_BD6B,
            0x5BE0_CD19_137E_2179,
        ]);
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        for (digest, start, message, expected) in [
            (Digest::Sha1, &sha1, &b"abc"[..], "a9993e364706816aba3e25717850c26c9cd0d89d"),
            (Digest::Sha1, &sha1, long, "84983e441c3bd26ebaae4aa1f95129e5e54670f1"),
            (
                Digest::Sha256,
                &sha256,
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                Digest::Sha256,
                &sha256,
                long,
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                Digest::Sha512,
                &sha512,
                b"abc",
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
                 2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            ),
        ] {
            let mut state = start.clone();
            let count = (8 * message.len() as u128).to_be_bytes();
            digest.complete(&mut state, message, &count[16 - digest.count_length()..]);
            assert_eq!(digits(&state), expected, "{digest:?}");
        }
    }
}
