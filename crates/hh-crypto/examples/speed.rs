// SPDX-License-Identifier: QPL-1.0

//! Measures the speed of each algorithm with synthetic data.

use std::hint::black_box;
use std::time::Instant;

use hh_crypto::{Algorithm, Cipher, Digest, LONGEST_KEY, Mode, ghash};

/// The number of bytes in one operation. This is the longest part that the CPU processes.
const PART: usize = 256;
/// The number of operations in one measurement.
const COUNT: u32 = 4_000;

/// Measures an operation five times, and shows the best result.
///
/// - `name`: the name of the operation.
/// - `operation`: the operation on the data.
fn measure(name: &str, mut operation: impl FnMut(&mut [u8; PART])) {
    let mut data = [7; PART];
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            (0..COUNT).for_each(|_| operation(black_box(&mut data)));
            start.elapsed() / COUNT
        })
        .min()
        .expect("there are five measurements");
    let speed = PART as f64 / best.as_secs_f64() / 1e6;
    println!("{name:60} {:6} ns {speed:6.0} MB/s", best.as_nanos());
}

fn main() {
    let key: [u8; LONGEST_KEY] = std::array::from_fn(|index| index as u8);
    for algorithm in [Algorithm::Dea, Algorithm::Tdea192, Algorithm::Aes128, Algorithm::Aes256] {
        let key = &key[..algorithm.key_length()];
        measure(&format!("{algorithm:?}, prepare the key"), |_| {
            black_box(Cipher::new(algorithm, black_box(key)));
        });
        let cipher = Cipher::new(algorithm, key);
        let block = algorithm.block_length();
        let mut modes = vec![
            Mode::Independent { decipher: false },
            Mode::Chained { decipher: false },
            Mode::Chained { decipher: true },
            Mode::CipherFeedback { decipher: false, unit: block },
            Mode::OutputFeedback,
            Mode::Authenticate,
        ];
        if algorithm.is_aes() {
            modes.push(Mode::Tweaked { decipher: false });
        }
        for mode in modes {
            let mut chain = vec![3; block];
            measure(&format!("{algorithm:?}, {mode:?}"), |data| {
                mode.apply(&cipher, &mut chain, data);
            });
        }
    }
    for digest in [Digest::Sha1, Digest::Sha256, Digest::Sha512] {
        let mut state = vec![1; digest.state_length()];
        measure(&format!("{digest:?}"), |data| digest.process(&mut state, data));
    }
    let mut chain = [1; 16];
    measure("Galois authentication code", |data| ghash(&mut chain, &[9; 16], data));
}
