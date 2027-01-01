// SPDX-License-Identifier: QPL-1.0

//! The ciphers, message digests and random numbers of the message-security assist.
//!
//! The functions in this crate operate on bytes only. They know nothing about the CPU and
//! main storage. The crates of the RustCrypto project supply AES, the message digests and the
//! Galois field. They use the cryptographic vector instructions of the host, if it has them.

mod cipher;
mod dea;
mod digest;
mod field;
mod generator;
mod mode;
mod wrapping;

pub use cipher::{Algorithm, Cipher, LONGEST_BLOCK, LONGEST_KEY};
pub use digest::{Digest, LONGEST_DIGEST_BLOCK, LONGEST_STATE};
pub use field::{ghash, multiply_by_power_of_x};
pub use generator::{GENERATOR_BLOCK, GENERATOR_STATE, Generator, fill_random};
pub use mode::Mode;
pub use wrapping::{IDENTIFICATION, LONGEST_PATTERN, WrappingKeys};

/// Changes each byte of a buffer with an exclusive OR.
///
/// - `data`: the buffer.
/// - `other`: the other bytes. The function uses only as many as the buffer has.
#[inline(always)]
fn xor(data: &mut [u8], other: &[u8]) {
    for (byte, other) in data.iter_mut().zip(other) {
        *byte ^= other;
    }
}
