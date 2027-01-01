// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Translation of long operands.
//!
//! This version does not contain the Unicode instructions of the feature. Each of

//! Extended-translation facility 3: instructions for Unicode characters.

use super::handlers::{convert_characters, translate_and_test};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::long_operand::AMOUNT;
use crate::program::{ProgramCode, Trap};
use crate::search::find_pair;
use crate::space::Space;
use crate::unicode::{Utf8, Utf16, Utf32};

/// The name of [`ExtendedTranslation3`].
const NAME: &str = "extended-translation-3";

/// Extended-translation facility 3.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedTranslation3;

impl<A: Arch> Feature<A> for ExtendedTranslation3 {
    fn name(&self) -> &'static str {
        NAME
    }

    fn facilities(&self) -> &'static [u16] {
        &[22]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB9B0), "CU14", convert_characters::<A, Utf8, Utf32>);
        set.add(Two(0xB9B1), "CU24", convert_characters::<A, Utf16, Utf32>);
        set.add(Two(0xB9B2), "CU41", convert_characters::<A, Utf32, Utf8>);
        set.add(Two(0xB9B3), "CU42", convert_characters::<A, Utf32, Utf16>);
        set.add(Two(0xB9BE), "SRSTU", search_string_unicode);
        set.add(One(0xD0), "TRTR", translate_and_test::<A, true>);
    }
}

/// The enhancement of extended-translation facility 3. It adds a mask to the
/// instructions that read UTF-8 or UTF-16, which examine the facility bit.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedTranslation3Enhancement;

impl<A: Arch> Feature<A> for ExtendedTranslation3Enhancement {
    fn name(&self) -> &'static str {
        "extended-translation-3-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[30]
    }

    fn requires(&self) -> &'static [&'static str] {
        &[NAME]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// `SRSTU`: looks for a character of two bytes in the storage from `r2` up to, but not
/// including, `r1`.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low half of register 0 contains the character.
fn search_string_unicode<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let special: u32 = cpu.register(Register::new(0));
    let special = u16::try_from(special).map_err(|_| ProgramCode::SPECIFICATION)?.to_be_bytes();
    let (end, mut address) = (cpu.address_register(op.r1), cpu.address_register(op.r2));
    // If the end is in the middle of a character, the string contains the character.
    // The end can have a lower address. The string then wraps to address zero.
    let distance = cpu.wrap(end.wrapping_sub(address));
    let length = cpu.wrap(distance + distance % 2);
    let amount = length.min(AMOUNT);
    let mut buffer = [0; 256];
    let mut processed = 0;
    while processed < amount {
        // Do not read from the next block of storage before it is necessary.
        let available = cpu.block_remainder(address) & !1;
        let part = available.clamp(2, 256).min(amount - processed);
        let bytes = &mut buffer[..part as usize];
        cpu.fetch_bytes(Space::from(op.r2).at(address), bytes)?;
        let (characters, _) = bytes.as_chunks::<2>();
        if let Some(index) = find_pair(characters, characters, |a, _| a == special) {
            cpu.set_address_register(op.r1, cpu.wrap(address + 2 * index as u64));
            cpu.psw.condition = 1;
            return Ok(());
        }
        address = cpu.wrap(address.wrapping_add(part));
        processed += part;
    }
    if processed == length {
        cpu.psw.condition = 2;
        return Ok(());
    }
    cpu.set_address_register(op.r2, address);
    cpu.psw.condition = 3;
    Ok(())
}
