// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// DECIMAL.C    (C) Copyright Roger Bowler, 1991-2012
//              (C) and others 2013-2022
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esame.c and decimal.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Extended-translation facility 2: instructions for ASCII and UTF-16 characters.

use super::handlers::{compare_long_extended, move_long_extended, translate_characters};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Rsl, Ss};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Six, Two};
use crate::packed::{MINUS_SIGNS, PLUS, PLUS_SIGNS};
use crate::program::{ProgramCode, Trap};

/// The name of [`ExtendedTranslation2`].
const NAME: &str = "extended-translation-2";

/// Extended-translation facility 2.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedTranslation2;

impl<A: Arch> Feature<A> for ExtendedTranslation2 {
    fn name(&self) -> &'static str {
        NAME
    }

    fn facilities(&self) -> &'static [u16] {
        &[16]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Six(0xEB, 0x8E), "MVCLU", move_long_extended::<A, true, 2>);
        set.add(Six(0xEB, 0x8F), "CLCLU", compare_long_extended::<A, true, 2>);
        set.add(Two(0xB990), "TRTT", translate_characters::<A, u16, u16>);
        set.add(Two(0xB991), "TRTO", translate_characters::<A, u16, u8>);
        set.add(Two(0xB992), "TROT", translate_characters::<A, u8, u16>);
        set.add(Two(0xB993), "TROO", translate_characters::<A, u8, u8>);
        set.add(One(0xE9), "PKA", pack_characters::<A, 1>);
        set.add(One(0xE1), "PKU", pack_characters::<A, 2>);
        set.add(One(0xEA), "UNPKA", unpack_characters::<A, 1>);
        set.add(One(0xE2), "UNPKU", unpack_characters::<A, 2>);
        set.add(Six(0xEB, 0xC0), "TP", test_decimal);
    }
}

/// The enhancement of extended-translation facility 2. It adds a mask to `TRTT`,
/// `TRTO`, `TROT` and `TROO`, which examine the facility bit.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedTranslation2Enhancement;

impl<A: Arch> Feature<A> for ExtendedTranslation2Enhancement {
    fn name(&self) -> &'static str {
        "extended-translation-2-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[24]
    }

    fn requires(&self) -> &'static [&'static str] {
        &[NAME]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// The number of digits in a packed decimal number of 16 bytes.
const DIGITS: usize = 31;
/// The maximum number of characters for `PKA`, `UNPKA` and similar instructions.
const CHARACTERS: usize = DIGITS + 1;
/// The character for the digit zero.
const ZERO: u8 = b'0';

/// Examines the length of an operand that contains characters.
///
/// - `SIZE`: the number of bytes in a character.
/// - `length`: the length in bytes.
fn require_characters<const SIZE: usize>(length: u64) -> Result<usize, Trap> {
    let length = length as usize;
    if length > CHARACTERS * SIZE || !length.is_multiple_of(SIZE) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    Ok(length)
}

/// `PKA`, `PKU`: changes digit characters into a packed decimal number of 16 bytes.
/// The sign is always plus. The instruction does not examine the characters.
///
/// - `SIZE`: the number of bytes in a character.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The length is that of the second operand.
fn pack_characters<A: Arch, const SIZE: usize>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let length = require_characters::<SIZE>(op.length)?;
    let mut buffer = [0; 2 * CHARACTERS];
    let characters = &mut buffer[..length];
    cpu.fetch_bytes(cpu.operand(op.a2), characters)?;

    // The digits are on the right, and the sign comes after them.
    let mut digits = [0; CHARACTERS + 1];
    digits[CHARACTERS] = PLUS;
    for (digit, character) in
        digits[CHARACTERS - length / SIZE..].iter_mut().zip(characters.as_chunks::<SIZE>().0)
    {
        *digit = character[SIZE - 1];
    }
    // The result has no space for the first of 32 digits.
    let mut packed = [0; 16];
    for (byte, pair) in packed.iter_mut().zip(digits[1..].as_chunks::<2>().0) {
        *byte = pair[0] << 4 | pair[1] & 0x0F;
    }
    cpu.store_bytes(cpu.operand(op.a1), &packed)
}

/// `UNPKA`, `UNPKU`: changes a packed decimal number of 16 bytes into characters. The
/// condition code shows the sign.
///
/// - `SIZE`: the number of bytes in a character.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The length is that of the first operand.
fn unpack_characters<A: Arch, const SIZE: usize>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let length = require_characters::<SIZE>(op.length)?;
    let mut packed = [0; 16];
    cpu.fetch_bytes(cpu.operand(op.a2), &mut packed)?;

    let mut digits = [0; CHARACTERS + 1];
    for (pair, byte) in digits[1..].as_chunks_mut::<2>().0.iter_mut().zip(packed) {
        pair.copy_from_slice(&[byte >> 4, byte & 0x0F]);
    }
    let mut buffer = [0; 2 * CHARACTERS];
    for (character, digit) in buffer.as_chunks_mut::<SIZE>().0.iter_mut().zip(digits) {
        character[SIZE - 1] = digit | ZERO;
    }
    // If the operand is shorter, it loses digits on the left.
    let characters = &buffer[..CHARACTERS * SIZE];
    cpu.store_bytes(cpu.operand(op.a1), &characters[characters.len() - length..])?;
    cpu.psw.condition = match digits[CHARACTERS] {
        sign if PLUS_SIGNS.contains(&sign) => 0,
        sign if MINUS_SIGNS.contains(&sign) => 1,
        _ => 3,
    };
    Ok(())
}

/// `TP`: examines the digits and the sign of a packed decimal number. Condition code 1
/// shows an incorrect sign, 2 shows an incorrect digit, and 3 shows both.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn test_decimal<A: Arch>(cpu: &mut Cpu<A>, op: Rsl) -> Result<(), Trap> {
    let mut packed = [0; 16];
    let packed = &mut packed[..op.length as usize];
    cpu.fetch_bytes(cpu.operand(op.a1), packed)?;
    let last = packed.len() - 1;
    let sign = packed[last] & 0x0F;
    // Put a correct digit in the place of the sign, and examine all digits together.
    packed[last] &= 0xF0;
    let is_incorrect = |byte: u8| (byte >> 4 > 9) | (byte & 0x0F > 9);
    let has_error = packed.iter().fold(false, |error, &byte| error | is_incorrect(byte));
    cpu.psw.condition = u8::from(has_error) << 1 | u8::from(sign <= 9);
    Ok(())
}
