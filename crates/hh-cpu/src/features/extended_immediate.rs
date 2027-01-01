// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The extended-immediate facility: immediate operands of 32 bits, and loads of bytes
//! and halfwords.

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Ril, Rre, Rxy, SecondOperand};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, Six, Two};
use crate::operand::HighWord;
use crate::operation::{
    add, add_logical, and, calculate, compare, compare_logical, load, load_and_test, or, replace,
    subtract_logical, test, xor,
};
use crate::program::Trap;

/// The extended-immediate facility.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedImmediate;

impl Feature<ZArch> for ExtendedImmediate {
    fn name(&self) -> &'static str {
        "extended-immediate"
    }

    fn facilities(&self) -> &'static [u16] {
        &[21]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        // Immediate operands. The type of the operand in the register selects the half
        // that the instruction changes.
        set.add(Nibble(0xC0, 0x1), "LGFI", load::<A, Ril, u64, i32>());
        set.add(Nibble(0xC0, 0x6), "XIHF", calculate::<A, Ril, HighWord, u32>(xor));
        set.add(Nibble(0xC0, 0x7), "XILF", calculate::<A, Ril, u32, u32>(xor));
        set.add(Nibble(0xC0, 0x8), "IIHF", load::<A, Ril, HighWord, u32>());
        set.add(Nibble(0xC0, 0x9), "IILF", load::<A, Ril, u32, u32>());
        set.add(Nibble(0xC0, 0xA), "NIHF", calculate::<A, Ril, HighWord, u32>(and));
        set.add(Nibble(0xC0, 0xB), "NILF", calculate::<A, Ril, u32, u32>(and));
        set.add(Nibble(0xC0, 0xC), "OIHF", calculate::<A, Ril, HighWord, u32>(or));
        set.add(Nibble(0xC0, 0xD), "OILF", calculate::<A, Ril, u32, u32>(or));
        set.add(Nibble(0xC0, 0xE), "LLIHF", replace::<A, Ril, u64, u32>(|_, high| high << 32));
        set.add(Nibble(0xC0, 0xF), "LLILF", load::<A, Ril, u64, u32>());

        set.add(Nibble(0xC2, 0x4), "SLGFI", calculate::<A, Ril, u64, u32>(subtract_logical));
        set.add(Nibble(0xC2, 0x5), "SLFI", calculate::<A, Ril, u32, u32>(subtract_logical));
        set.add(Nibble(0xC2, 0x8), "AGFI", calculate::<A, Ril, u64, i32>(add));
        set.add(Nibble(0xC2, 0x9), "AFI", calculate::<A, Ril, u32, i32>(add));
        set.add(Nibble(0xC2, 0xA), "ALGFI", calculate::<A, Ril, u64, u32>(add_logical));
        set.add(Nibble(0xC2, 0xB), "ALFI", calculate::<A, Ril, u32, u32>(add_logical));
        set.add(Nibble(0xC2, 0xC), "CGFI", test::<A, Ril, u64, i32>(compare));
        set.add(Nibble(0xC2, 0xD), "CFI", test::<A, Ril, u32, i32>(compare));
        set.add(Nibble(0xC2, 0xE), "CLGFI", test::<A, Ril, u64, u32>(compare_logical));
        set.add(Nibble(0xC2, 0xF), "CLFI", test::<A, Ril, u32, u32>(compare_logical));

        // Loads.
        set.add(Two(0xB926), "LBR", load::<A, Rre, u32, i8>());
        set.add(Two(0xB927), "LHR", load::<A, Rre, u32, i16>());
        set.add(Two(0xB906), "LGBR", load::<A, Rre, u64, i8>());
        set.add(Two(0xB907), "LGHR", load::<A, Rre, u64, i16>());
        set.add(Two(0xB994), "LLCR", load::<A, Rre, u32, u8>());
        set.add(Two(0xB995), "LLHR", load::<A, Rre, u32, u16>());
        set.add(Two(0xB984), "LLGCR", load::<A, Rre, u64, u8>());
        set.add(Two(0xB985), "LLGHR", load::<A, Rre, u64, u16>());
        set.add(Six(0xE3, 0x94), "LLC", load::<A, Rxy, u32, u8>());
        set.add(Six(0xE3, 0x95), "LLH", load::<A, Rxy, u32, u16>());
        set.add(Six(0xE3, 0x12), "LT", calculate::<A, Rxy, u32, u32>(load_and_test));
        set.add(Six(0xE3, 0x02), "LTG", calculate::<A, Rxy, u64, u64>(load_and_test));

        set.add(Two(0xB983), "FLOGR", find_leftmost_one);
    }
}

/// `FLOGR`: finds the first bit that is one. The even register of the pair gets the
/// number of the bit, or 64. The odd register gets the operand without that bit.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn find_leftmost_one(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let value: u64 = op.second(cpu)?;
    let position = value.leading_zeros();
    cpu.set_register(op.r1, u64::from(position));
    let first_one = (1_u64 << 63).checked_shr(position).unwrap_or(0);
    cpu.set_register(op.r1.next(), value & !first_one);
    cpu.psw.condition = if value == 0 { 0 } else { 2 };
    Ok(())
}
