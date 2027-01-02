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
    branch_on_count, branch_on_count_register, branch_on_index, compare_and_swap,
    compare_characters_under_mask, convert_to_binary, convert_to_decimal, divide_logical,
    divide_single, fetch_multiple, insert_characters_under_mask, load_control, load_multiple,
    load_real_address, load_reversed, multiply_logical, multiply_single, registers, rotate, shift,
    shift_signed, store, store_characters_under_mask, store_control, store_multiple,
    store_reversed,
};
use super::relative_immediate::{
    branch_relative_on_count, branch_relative_on_index, test_register_under_mask,
};
use crate::access::Access;
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Ri, Rre, Rs, Rsy, Rxy, S, SsE, Sse};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, One, Six, Two};
use crate::operand::HighWord;
use crate::operation::{
    add, add_logical, and, calculate, calculate_with_carry, compare, compare_logical, load,
    load_and_test, load_complement, load_negative, load_positive, or, replace, shift_left,
    shift_right, subtract, subtract_logical, test, xor,
};
use crate::program::Trap;

/// The 64-bit instructions of z/Architecture.
#[derive(Clone, Copy, Debug)]
pub struct ZArchitecture;

/// Adds the two instructions, register and storage, of one 64-bit operation.
///
/// - `set`: the installer.
/// - `code`: byte 1 of the register instruction, which is also byte 5 of the storage
///   instruction.
/// - `names`: the two mnemonics.
/// - `handler`: the handler or the handler maker.
/// - `operand`: the type of the second operand.
/// - `operation`: the operation, for a handler maker.
macro_rules! pair {
    ($set:ident, $code:literal, $names:expr, $make:ident::<$operand:ty>($operation:expr)) => {
        $set.add(Two(0xB900 | $code), $names.0, $make::<ZArch, Rre, u64, $operand>($operation));
        $set.add(Six(0xE3, $code), $names.1, $make::<ZArch, Rxy, u64, $operand>($operation));
    };
    ($set:ident, $code:literal, $names:expr, $handler:ident::<$operand:ty>) => {
        $set.add(Two(0xB900 | $code), $names.0, $handler::<ZArch, Rre, $operand>);
        $set.add(Six(0xE3, $code), $names.1, $handler::<ZArch, Rxy, $operand>);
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
        &["general", "relative-immediate", "n3-instructions"]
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
        set.add(Six(0xEB, 0x96), "LMH", load_multiple::<A, HighWord, true>);
        set.add(Six(0xEB, 0x26), "STMH", store_multiple::<A, HighWord, true>);
        set.add(One(0xEF), "LMD", load_multiple_disjoint);
        set.add(Six(0xE3, 0x8F), "LPQ", load_pair_from_quadword);
        set.add(Six(0xE3, 0x8E), "STPQ", store_pair_to_quadword);
        pair!(set, 0x17, ("LLGTR", "LLGT"), replace::<u32>(|_, second| second & 0x7FFF_FFFF));
        pair!(set, 0x0F, ("LRVGR", "LRVG"), load_reversed::<u64>);
        set.add(Six(0xE3, 0x2F), "STRVG", store_reversed::<A, u64>);

        set.add(Six(0xEB, 0x80), "ICMH", insert_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x2C), "STCMH", store_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x20), "CLMH", compare_characters_under_mask::<A, true, true>);
        set.add(Six(0xEB, 0x30), "CSG", compare_and_swap::<A, u64, true>);
        set.add(Six(0xEB, 0x3E), "CDSG", compare_double_and_swap_long);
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
        pair!(set, 0x86, ("MLGR", "MLG"), multiply_logical::<u64>);
        pair!(set, 0x87, ("DLGR", "DLG"), divide_logical::<u64>);
        pair!(set, 0x0D, ("DSGR", "DSG"), divide_single::<u64>);
        pair!(set, 0x1D, ("DSGFR", "DSGF"), divide_single::<i32>);
        set.add(Two(0xB988), "ALCGR", calculate_with_carry::<A, Rre, u64, false>);
        set.add(Two(0xB989), "SLBGR", calculate_with_carry::<A, Rre, u64, true>);
        set.add(Six(0xE3, 0x88), "ALCG", calculate_with_carry::<A, Rxy, u64, false>);
        set.add(Six(0xE3, 0x89), "SLBG", calculate_with_carry::<A, Rxy, u64, true>);
        set.add(Six(0xEB, 0x0A), "SRAG", shift_signed::<A, u64>(shift_right));
        set.add(Six(0xEB, 0x0B), "SLAG", shift_signed::<A, u64>(shift_left));
        set.add(Six(0xEB, 0x0C), "SRLG", shift::<A, u64>(|value, count| value >> count));
        set.add(Six(0xEB, 0x0D), "SLLG", shift::<A, u64>(|value, count| value << count));
        set.add(Six(0xEB, 0x1C), "RLLG", rotate::<A, u64>);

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
        set.add(Two(0xB946), "BCTGR", branch_on_count_register::<A, u64, true>);

        // Immediate operands of 16 bits, for each halfword of a register.
        halfword_instructions::<48>(set, 0, ["IIHH", "NIHH", "OIHH", "LLIHH"]);
        halfword_instructions::<32>(set, 1, ["IIHL", "NIHL", "OIHL", "LLIHL"]);
        halfword_instructions::<16>(set, 2, ["IILH", "NILH", "OILH", "LLILH"]);
        halfword_instructions::<0>(set, 3, ["IILL", "NILL", "OILL", "LLILL"]);

        set.add(Six(0xEB, 0x44), "BXHG", branch_on_index::<A, u64, true, true>);
        set.add(Six(0xEB, 0x45), "BXLEG", branch_on_index::<A, u64, true, false>);
        set.add(Six(0xEC, 0x44), "BRXHG", branch_relative_on_index::<A, u64, true>);
        set.add(Six(0xEC, 0x45), "BRXLG", branch_relative_on_index::<A, u64, false>);

        // Program status.
        set.add(Six(0xE3, 0x03), "LRAG", load_real_address::<A, true, true>);
        set.add(Two(0xE502), "STRAG", store_real_address);
        set.add(Two(0xB905), "LURAG", load_using_real_address::<A, u64>);
        set.add(Two(0xB925), "STURG", store_using_real_address::<A, u64>);
        set.add(Two(0x010E), "SAM64", set_addressing_mode::<A, 64>);
        set.add(Two(0xB99D), "ESEA", exchange_extended_authority);
        set.add(Two(0xB2B2), "LPSWE", load_program_status_word_extended);
    }
}

/// `ESEA`: exchanges the extended authorization index in control register 8 and a new one.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. `r1` contains the new index in its last 16 bits. The 16 bits before
///   them receive the old index.
fn exchange_extended_authority<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    const AUTHORITY: Register = Register::new(8);
    cpu.require_supervisor()?;
    let new: u32 = cpu.register(op.r1);
    let old: u32 = cpu.control_register(AUTHORITY);
    cpu.set_register(op.r1, old & 0xFFFF_0000 | new & 0xFFFF);
    cpu.set_control_register(AUTHORITY, new << 16 | old & 0xFFFF);
    Ok(())
}

/// `STRAG`: stores the real address that the translation tables give for a virtual
/// address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_real_address(cpu: &mut Cpu<ZArch>, op: Sse) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (target, at) = (cpu.operand(op.a1), cpu.operand(op.a2));
    cpu.require_alignment(target.address, 8)?;
    let mapping = cpu.map(at).map_err(|fault| cpu.translation_exception(fault, at, None))?;
    cpu.store(target, mapping.real)
}

/// `LPSWE`: replaces the PSW with a 16-byte PSW.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn load_program_status_word_extended(cpu: &mut Cpu<ZArch>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 8)?;
    let mut bytes = [0; 16];
    cpu.fetch_bytes(at, &mut bytes)?;
    cpu.load_psw(ZArch::decode_psw(&bytes))
}

/// Adds the instructions `II`, `NI`, `OI` and `LLI` for one halfword of a register.
///
/// - `SHIFT`: the number of register bits to the right of the halfword.
/// - `set`: the installer.
/// - `code`: the low two bits of the operation code.
/// - `names`: the mnemonics.
fn halfword_instructions<const SHIFT: u32>(
    set: &mut Installer<ZArch>,
    code: u8,
    names: [&'static str; 4],
) {
    set.add(Nibble(0xA5, code), names[0], |cpu: &mut Cpu<ZArch>, op: Ri| {
        let others = cpu.register::<u64>(op.r1) & !(0xFFFF << SHIFT);
        cpu.set_register(op.r1, others | u64::from(op.i2 as u16) << SHIFT);
        Ok(())
    });
    set.add(Nibble(0xA5, 4 | code), names[1], |cpu: &mut Cpu<ZArch>, op: Ri| {
        let register: u64 = cpu.register(op.r1);
        let result = (register >> SHIFT) as u16 & op.i2 as u16;
        cpu.set_register(op.r1, register & !(0xFFFF << SHIFT) | u64::from(result) << SHIFT);
        cpu.psw.condition = u8::from(result != 0);
        Ok(())
    });
    set.add(Nibble(0xA5, 8 | code), names[2], |cpu: &mut Cpu<ZArch>, op: Ri| {
        let result = cpu.register::<u64>(op.r1) | u64::from(op.i2 as u16) << SHIFT;
        cpu.set_register(op.r1, result);
        cpu.psw.condition = u8::from((result >> SHIFT) as u16 != 0);
        Ok(())
    });
    set.add(Nibble(0xA5, 12 | code), names[3], |cpu: &mut Cpu<ZArch>, op: Ri| {
        cpu.set_register(op.r1, u64::from(op.i2 as u16) << SHIFT);
        Ok(())
    });
}

/// `LMD`: loads the high halves of registers from one storage operand, and the low
/// halves from a different operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_multiple_disjoint(cpu: &mut Cpu<ZArch>, op: SsE) -> Result<(), Trap> {
    let part = |a2| Rs::<false> { r1: op.r1, r3: op.r3, a2 };
    // Calculate all addresses, and find all exceptions, before a register changes.
    let high = fetch_multiple::<_, HighWord, false>(cpu, part(op.a2))?;
    let low = fetch_multiple::<_, u32, false>(cpu, part(op.a4))?;
    for (register, (high, low)) in registers(op.r1, op.r3).zip(high.into_iter().zip(low)) {
        cpu.set_register(register, HighWord(high));
        cpu.set_register(register, low);
    }
    Ok(())
}

/// `CDSG`: does the function of `CSG` with two pairs of 64-bit registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn compare_double_and_swap_long(cpu: &mut Cpu<ZArch>, op: Rsy) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    cpu.require_even(op.r3)?;
    let absolute = cpu.quadword(cpu.operand(op.a2), Access::Store)?;
    let expected = cpu.quadword_register(op.r1);
    let new = cpu.quadword_register(op.r3);
    let old = cpu.storage().compare_and_swap(absolute, expected, new)?;
    cpu.psw.condition = u8::from(old != expected);
    if old != expected {
        cpu.set_quadword_register(op.r1, old);
    }
    Ok(())
}

/// `LPQ`: loads two registers from storage with one access.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_pair_from_quadword(cpu: &mut Cpu<ZArch>, op: Rxy) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let absolute = cpu.quadword(cpu.operand(op.a2), Access::Fetch)?;
    let value = cpu.storage().load(absolute)?;
    cpu.set_quadword_register(op.r1, value);
    Ok(())
}

/// `STPQ`: stores two registers with one access.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn store_pair_to_quadword(cpu: &mut Cpu<ZArch>, op: Rxy) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    let absolute = cpu.quadword(cpu.operand(op.a2), Access::Store)?;
    Ok(cpu.storage().store(absolute, cpu.quadword_register(op.r1))?)
}
