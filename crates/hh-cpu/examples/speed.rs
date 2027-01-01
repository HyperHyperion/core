// SPDX-License-Identifier: QPL-1.0

//! Measures the speed of the interpreter with a small loop.
//!
//! Run it with `cargo run --release -p hh-cpu --example speed`. The loop uses
//! registers, storage and a branch. It does not represent a real workload.

use std::sync::Arc;
use std::time::Instant;

use hh_cpu::{Cpu, FeatureSet, ZArch};
use hh_processor::Processor;
use hh_storage::MainStorage;

/// The number of instructions in one measurement.
const INSTRUCTIONS: u64 = 100_000_000;

/// The program: `L 1,0x800; AHI 1,1; ST 1,0x800; LR 2,1; NR 2,3; LTR 2,2;
/// BRC 15,loop`.
const LOOP: [u8; 24] = [
    0x58, 0x10, 0x08, 0x00, 0xA7, 0x1A, 0x00, 0x01, 0x50, 0x10, 0x08, 0x00, 0x18, 0x21, 0x14, 0x23,
    0x12, 0x22, 0xA7, 0xF4, 0xFF, 0xF7, 0x00, 0x00,
];

/// The PSW that starts the loop.
const PSW: [u8; 16] = [0, 0, 0, 1, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x02, 0];

/// Runs the loop and prints the speed.
fn main() {
    let storage = Arc::new(MainStorage::new(0x1_0000).expect("the size is valid"));
    storage.write(0x1A0, &PSW).expect("the address is valid");
    storage.write(0x200, &LOOP).expect("the address is valid");
    let features = FeatureSet::<ZArch>::default().build().expect("the features are valid");
    let mut cpu = Cpu::new(storage, Arc::default(), Arc::new(features));
    cpu.restart();
    for _ in 0..3 {
        let start = Instant::now();
        let exit = cpu.run(INSTRUCTIONS);
        let seconds = start.elapsed().as_secs_f64();
        println!(
            "{:.0} million instructions per second ({exit:?})",
            INSTRUCTIONS as f64 / seconds / 1e6
        );
    }
}
