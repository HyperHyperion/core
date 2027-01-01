// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The 64-bit instructions of z/Architecture.
//!
//! This version does not contain all of them. Each instruction that is missing
//! causes an operation exception.

use super::bimodal_addressing::set_addressing_mode;
use super::control::{load_using_real_address, store_using_real_address};
use super::handlers::{
    branch_on_count, branch_on_index, compare_and_swap, compare_characters_under_mask,
    convert_to_binary, convert_to_decimal, insert_characters_under_mask, load_control,
    load_multiple, multiply_single, store, store_characters_under_mask, store_control,
    store_multiple,
};
use super::relative_immediate::{
    branch_relative_on_count, branch_relative_on_index, test_register_under_mask,
};
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Ri, Rre, Rxy, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, Six, Two};
use crate::operation::{
    add, add_logical, and, calculate, compare, compare_logical, load, load_and_test,
    load_complement, load_negative, load_positive, or, replace, subtract, subtract_logical, test,
    xor,
};
use crate::program::Trap;

/// The 64-bit instructions of z/Architecture.
#[derive(Clone, Copy, Debug)]
pub struct ZArchitecture;

/// Adds the two instructions, register and storage, of one 64-bit operation.
///
/// - `set`: the installer.
/// - `codes`: byte 1 of the register instruction, which is also byte 5 of the
///   storage instruction.
/// - `names`: the two mnemonics.
/// - `make`: the handler maker.
/// - `operand`: the type of the second operand.
/// - `operation`: the operation.
macro_rules! pair {
    ($set:ident, $code:literal, $names:expr, $make:ident::<$operand:ty>($operation:expr)) => {
        $set.add(Two(0xB900 | $code), $names.0, $make::<ZArch, Rre, u64, $operand>($operation));
        $set.add(Six(0xE3, $code), $names.1, $make::<ZArch, Rxy, u64, $operand>($operation));
    };
}

impl Feature<ZArch> for ZArchitecture {
    fn name(&self) -> &'static str {
        "z-architecture"
    }

    fn facilities(&self) -> &'static [u16] {
        // z/Architecture is installed, and is active.
        &[1, 2]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["general", "relative-immediate"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        // Loads and stores.
        set.add(Two(0xB904), "LGR", load::<A, Rre, u64, u64>());
        set.add(Two(0xB914), "LGFR", load::<A, Rre, u64, i32>());
        set.add(Two(0xB916), "LLGFR", load::<A, Rre, u64, u32>());
        set.add(Six(0xE3, 0x04), "LG", load::<A, Rxy, u64, u64>());
        set.add(Six(0xE3, 0x14), "LGF", load::<A, Rxy, u64, i32>());
        set.add(Six(0xE3, 0x15), "LGH", load::<A, Rxy, u64, i16>());
        set.add(Six(0xE3, 0x16), "LLGF", load::<A, Rxy, u64, u32>());
        set.add(Six(0xE3, 0x90), "LLGC", load::<A, Rxy, u64, u8>());
        set.add(Six(0xE3, 0x91), "LLGH", load::<A, Rxy, u64, u16>());
        set.add(Six(0xE3, 0x24), "STG", store::<A, u64, true>);
        set.add(Six(0xEB, 0x04), "LMG", load_multiple::<A, u64, true>);
        set.add(Six(0xEB, 0x24), "STMG", store_multiple::<A, u64, true>);

        set.add(Six(0xEB, 0x80), "ICMH", insert_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x2C), "STCMH", store_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x20), "CLMH", compare_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x30), "CSG", compare_and_swap::<A, u64, true>);
        set.add(Six(0xEB, 0x2F), "LCTLG", load_control::<A, u64, true>);
        set.add(Six(0xEB, 0x25), "STCTG", store_control::<A, u64, true>);

        // Arithmetic.
        set.add(Two(0xB900), "LPGR", calculate::<A, Rre, u64, u64>(load_positive));
        set.add(Two(0xB901), "LNGR", calculate::<A, Rre, u64, u64>(load_negative));
        set.add(Two(0xB902), "LTGR", calculate::<A, Rre, u64, u64>(load_and_test));
        set.add(Two(0xB903), "LCGR", calculate::<A, Rre, u64, u64>(load_complement));
        set.add(Two(0xB910), "LPGFR", calculate::<A, Rre, u64, i32>(load_positive));
        set.add(Two(0xB911), "LNGFR", calculate::<A, Rre, u64, i32>(load_negative));
        set.add(Two(0xB912), "LTGFR", calculate::<A, Rre, u64, i32>(load_and_test));
        set.add(Two(0xB913), "LCGFR", calculate::<A, Rre, u64, i32>(load_complement));
        pair!(set, 0x08, ("AGR", "AG"), calculate::<u64>(add));
        pair!(set, 0x18, ("AGFR", "AGF"), calculate::<i32>(add));
        pair!(set, 0x09, ("SGR", "SG"), calculate::<u64>(subtract));
        pair!(set, 0x19, ("SGFR", "SGF"), calculate::<i32>(subtract));
        pair!(set, 0x0A, ("ALGR", "ALG"), calculate::<u64>(add_logical));
        pair!(set, 0x1A, ("ALGFR", "ALGF"), calculate::<u32>(add_logical));
        pair!(set, 0x0B, ("SLGR", "SLG"), calculate::<u64>(subtract_logical));
        pair!(set, 0x1B, ("SLGFR", "SLGF"), calculate::<u32>(subtract_logical));
        pair!(set, 0x0C, ("MSGR", "MSG"), replace::<u64>(multiply_single));
        pair!(set, 0x1C, ("MSGFR", "MSGF"), replace::<i32>(multiply_single));

        set.add(Six(0xE3, 0x0E), "CVBG", convert_to_binary::<A, u64, true>);
        set.add(Six(0xE3, 0x2E), "CVDG", convert_to_decimal::<A, u64, true>);

        // Comparisons and bit operations.
        pair!(set, 0x20, ("CGR", "CG"), test::<u64>(compare));
        pair!(set, 0x30, ("CGFR", "CGF"), test::<i32>(compare));
        pair!(set, 0x21, ("CLGR", "CLG"), test::<u64>(compare_logical));
        pair!(set, 0x31, ("CLGFR", "CLGF"), test::<u32>(compare_logical));
        pair!(set, 0x80, ("NGR", "NG"), calculate::<u64>(and));
        pair!(set, 0x81, ("OGR", "OG"), calculate::<u64>(or));
        pair!(set, 0x82, ("XGR", "XG"), calculate::<u64>(xor));

        // Immediate operands and branches.
        set.add(Nibble(0xA7, 0x2), "TMHH", test_register_under_mask::<A, 48>);
        set.add(Nibble(0xA7, 0x3), "TMHL", test_register_under_mask::<A, 32>);
        set.add(Nibble(0xA7, 0x7), "BRCTG", branch_relative_on_count::<A, u64>);
        set.add(Nibble(0xA7, 0x9), "LGHI", load::<A, Ri, u64, i16>());
        set.add(Nibble(0xA7, 0xB), "AGHI", calculate::<A, Ri, u64, i16>(add));
        set.add(Nibble(0xA7, 0xD), "MGHI", replace::<A, Ri, u64, i16>(multiply_single));
        set.add(Nibble(0xA7, 0xF), "CGHI", test::<A, Ri, u64, i16>(compare));
        set.add(Six(0xE3, 0x46), "BCTG", branch_on_count::<A, u64, true>);

        set.add(Six(0xEB, 0x44), "BXHG", branch_on_index::<A, u64, true, true>);
        set.add(Six(0xEB, 0x45), "BXLEG", branch_on_index::<A, u64, true, false>);
        set.add(Six(0xEC, 0x44), "BRXHG", branch_relative_on_index::<A, u64, true>);
        set.add(Six(0xEC, 0x45), "BRXLG", branch_relative_on_index::<A, u64, false>);

        // Program status.
        set.add(Two(0xB905), "LURAG", load_using_real_address::<A, u64>);
        set.add(Two(0xB925), "STURG", store_using_real_address::<A, u64>);
        set.add(Two(0x010E), "SAM64", set_addressing_mode::<A, 64>);
        set.add(Two(0xB98D), "EPSW", extract_psw);
        set.add(Two(0xB2B2), "LPSWE", load_program_status_word_extended);
    }
}

/// `LPSWE`: replaces the PSW with a 16-byte PSW.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn load_program_status_word_extended(cpu: &mut Cpu<ZArch>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let address = cpu.address(op.a2);
    cpu.require_alignment(address, 8)?;
    let mut bytes = [0; 16];
    cpu.fetch_bytes(address, &mut bytes)?;
    cpu.load_psw(ZArch::decode_psw(&bytes))
}

/// `EPSW`: writes the first two words of the PSW to registers. If the second
/// operand is register 0, the instruction writes only the first word.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn extract_psw(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    let psw = cpu.psw.to_16_bytes();
    let word = |start: usize| psw[start..start + 4].iter().fold(0, |w, &b| w << 8 | u32::from(b));
    cpu.set_register(op.r1, word(0));
    if op.r2.index() != 0 {
        cpu.set_register(op.r2, word(4));
    }
    Ok(())
}
