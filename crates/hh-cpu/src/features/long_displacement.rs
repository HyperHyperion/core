// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The long-displacement facility: storage operands with a signed 20-bit
//! displacement.
//!
//! This version does not contain all instructions of the facility. Thus the
//! feature does not report facility bit 18.

use super::access_registers::{load_access_multiple, load_address_extended, store_access_multiple};
use super::handlers::{
    change_byte, compare_and_swap, compare_characters_under_mask, compare_double_and_swap,
    compare_immediate, convert_to_binary, convert_to_decimal, insert_byte,
    insert_characters_under_mask, load_address, load_float, load_multiple, load_real_address,
    move_immediate, multiply_single, store, store_characters_under_mask, store_float,
    store_multiple, test_under_mask,
};
use crate::arch::ZArch;
use crate::feature::Feature;
use crate::format::Rxy;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Six;
use crate::operation::{
    add, add_logical, and, calculate, compare, compare_logical, load, or, replace, subtract,
    subtract_logical, test, xor,
};

/// The long-displacement facility.
#[derive(Clone, Copy, Debug)]
pub struct LongDisplacement;

impl Feature<ZArch> for LongDisplacement {
    fn name(&self) -> &'static str {
        "long-displacement"
    }

    fn facilities(&self) -> &'static [u16] {
        // The second bit tells that the instructions are not slow.
        &[18, 19]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        set.add(Six(0xE3, 0x58), "LY", load::<A, Rxy, u32, u32>());
        set.add(Six(0xE3, 0x78), "LHY", load::<A, Rxy, u32, i16>());
        set.add(Six(0xE3, 0x76), "LB", load::<A, Rxy, u32, i8>());
        set.add(Six(0xE3, 0x77), "LGB", load::<A, Rxy, u64, i8>());
        set.add(Six(0xE3, 0x73), "ICY", replace::<A, Rxy, u32, u8>(insert_byte));
        set.add(Six(0xE3, 0x71), "LAY", load_address::<A, true>);
        set.add(Six(0xE3, 0x13), "LRAY", load_real_address::<A, true, false>);
        set.add(Six(0xE3, 0x50), "STY", store::<A, u32, true>);
        set.add(Six(0xE3, 0x70), "STHY", store::<A, u16, true>);
        set.add(Six(0xE3, 0x72), "STCY", store::<A, u8, true>);
        set.add(Six(0xEB, 0x98), "LMY", load_multiple::<A, u32, true>);
        set.add(Six(0xEB, 0x90), "STMY", store_multiple::<A, u32, true>);
        set.add(Six(0xEB, 0x81), "ICMY", insert_characters_under_mask::<A, true, false>);
        set.add(Six(0xEB, 0x2D), "STCMY", store_characters_under_mask::<A, true, false>);
        set.add(Six(0xEB, 0x14), "CSY", compare_and_swap::<A, u32, true>);
        set.add(Six(0xEB, 0x31), "CDSY", compare_double_and_swap::<A, true>);
        set.add(Six(0xE3, 0x75), "LAEY", load_address_extended::<A, true>);
        set.add(Six(0xEB, 0x9A), "LAMY", load_access_multiple::<A, true>);
        set.add(Six(0xEB, 0x9B), "STAMY", store_access_multiple::<A, true>);

        set.add(Six(0xED, 0x64), "LEY", load_float::<A, Rxy, u32>);
        set.add(Six(0xED, 0x65), "LDY", load_float::<A, Rxy, u64>);
        set.add(Six(0xED, 0x66), "STEY", store_float::<A, u32, true>);
        set.add(Six(0xED, 0x67), "STDY", store_float::<A, u64, true>);

        set.add(Six(0xE3, 0x5A), "AY", calculate::<A, Rxy, u32, u32>(add));
        set.add(Six(0xE3, 0x7A), "AHY", calculate::<A, Rxy, u32, i16>(add));
        set.add(Six(0xE3, 0x5B), "SY", calculate::<A, Rxy, u32, u32>(subtract));
        set.add(Six(0xE3, 0x7B), "SHY", calculate::<A, Rxy, u32, i16>(subtract));
        set.add(Six(0xE3, 0x5E), "ALY", calculate::<A, Rxy, u32, u32>(add_logical));
        set.add(Six(0xE3, 0x5F), "SLY", calculate::<A, Rxy, u32, u32>(subtract_logical));
        set.add(Six(0xE3, 0x51), "MSY", replace::<A, Rxy, u32, u32>(multiply_single));
        set.add(Six(0xE3, 0x54), "NY", calculate::<A, Rxy, u32, u32>(and));
        set.add(Six(0xE3, 0x56), "OY", calculate::<A, Rxy, u32, u32>(or));
        set.add(Six(0xE3, 0x57), "XY", calculate::<A, Rxy, u32, u32>(xor));
        set.add(Six(0xE3, 0x59), "CY", test::<A, Rxy, u32, u32>(compare));
        set.add(Six(0xE3, 0x79), "CHY", test::<A, Rxy, u32, i16>(compare));
        set.add(Six(0xE3, 0x55), "CLY", test::<A, Rxy, u32, u32>(compare_logical));
        set.add(Six(0xEB, 0x21), "CLMY", compare_characters_under_mask::<A, true, false>);
        set.add(Six(0xE3, 0x06), "CVBY", convert_to_binary::<A, u32, true>);
        set.add(Six(0xE3, 0x26), "CVDY", convert_to_decimal::<A, u32, true>);

        set.add(Six(0xEB, 0x51), "TMY", test_under_mask::<A, true>);
        set.add(Six(0xEB, 0x52), "MVIY", move_immediate::<A, true>);
        set.add(Six(0xEB, 0x55), "CLIY", compare_immediate::<A, true>);
        set.add(Six(0xEB, 0x54), "NIY", change_byte::<A, true>(|byte, mask| byte & mask));
        set.add(Six(0xEB, 0x56), "OIY", change_byte::<A, true>(|byte, mask| byte | mask));
        set.add(Six(0xEB, 0x57), "XIY", change_byte::<A, true>(|byte, mask| byte ^ mask));
    }
}
