// SPDX-License-Identifier: QPL-1.0
// GENERAL3.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Translated to Rust from general3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The load/store-on-condition facility 2, and the load-and-zero-rightmost-byte
//! facility. The two have one facility bit.

use super::handlers::{load_on_condition, store_on_condition};
use crate::arch::ZArch;
use crate::feature::Feature;
use crate::format::{RieG, RrfC, Rsy, Rxy};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use crate::operand::HighWord;
use crate::operation::replace;

/// The load/store-on-condition facility 2.
#[derive(Clone, Copy, Debug)]
pub struct LoadStoreOnCondition2;

impl Feature<ZArch> for LoadStoreOnCondition2 {
    fn name(&self) -> &'static str {
        "load-store-on-condition-2"
    }

    fn facilities(&self) -> &'static [u16] {
        &[53]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["load-store-on-condition", "high-word"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        set.add(Six(0xEC, 0x42), "LOCHI", load_on_condition::<A, RieG, u32, i16>);
        set.add(Six(0xEC, 0x46), "LOCGHI", load_on_condition::<A, RieG, u64, i16>);
        set.add(Six(0xEC, 0x4E), "LOCHHI", load_on_condition::<A, RieG, HighWord, i16>);
        set.add(Two(0xB9E0), "LOCFHR", load_on_condition::<A, RrfC, HighWord, HighWord>);
        set.add(Six(0xEB, 0xE0), "LOCFH", load_on_condition::<A, Rsy, HighWord, u32>);
        set.add(Six(0xEB, 0xE1), "STOCFH", store_on_condition::<A, HighWord>);

        set.add(Six(0xE3, 0x3B), "LZRF", replace::<A, Rxy, u32, u32>(|_, value| value & !0xFF));
        set.add(Six(0xE3, 0x2A), "LZRG", replace::<A, Rxy, u64, u64>(|_, value| value & !0xFF));
        set.add(Six(0xE3, 0x3A), "LLZRGF", replace::<A, Rxy, u64, u32>(|_, value| value & !0xFF));
    }
}
