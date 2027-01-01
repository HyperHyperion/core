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

//! Handlers that change or find characters with a table, and that convert Unicode
//! characters.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, RrfC, Ss};
use crate::long_operand::{AMOUNT, LengthSize, LongOperand};
use crate::operand::Operand;
use crate::program::Trap;
use crate::psw::AddressMode;
use crate::space::{Location, Space};
use crate::unicode::{Encoding, Stop, convert, expansion};

/// The maximum number of bytes in one part of an operand.
const PART: u64 = 256;
/// The maximum number of bytes in a Unicode character.
const LONGEST_CHARACTER: u64 = 4;

/// The facility that adds a mask to the instructions of extended-translation
/// facility 2.
const TRANSLATION_2_ENHANCEMENT: u16 = 24;
/// The facility that adds a mask to the Unicode instructions.
const TRANSLATION_3_ENHANCEMENT: u16 = 30;

/// Returns true if the program turned on an option of a facility. The CPU ignores the
/// option if the facility is not installed.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `mask`: the mask. Its lowest bit turns on the option.
/// - `facility`: the facility bit.
fn has_option<A: Arch>(cpu: &Cpu<A>, mask: Register, facility: u16) -> bool {
    mask.number() & 1 != 0 && cpu.instructions().has_facility(facility)
}

/// `CU12`, `CU14`, `CU21`, `CU24`, `CU41`, `CU42`: converts characters from one
/// Unicode encoding to another.
///
/// - `S`, `T`: the encodings of the source and the target.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r2` are register pairs. The mask turns on the full
///   examination of each character.
pub fn convert_characters<A: Arch, S: Encoding, T: Encoding>(
    cpu: &mut Cpu<A>,
    op: RrfC,
) -> Result<(), Trap> {
    let mut target = LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    let mut source = LongOperand::read(cpu, op.r2, LengthSize::AddressMode)?;
    let is_strict = has_option(cpu, op.m3, TRANSLATION_3_ENHANCEMENT);
    // The result of one part must not have more than 256 bytes.
    let maximum = PART / expansion::<S, T>() as u64;
    let mut input = [0; PART as usize];
    let mut output = [0; PART as usize];
    let mut processed = 0;
    let mut minimum = 1;
    cpu.psw.condition = loop {
        // Examine the lengths before the access to storage.
        if source.length < S::UNIT as u64 {
            break Stop::Incomplete as u8;
        }
        if target.length < T::UNIT as u64 {
            break Stop::Full as u8;
        }
        if processed >= AMOUNT {
            break 3;
        }
        // Do not read from the next block of storage before it is necessary. The
        // program is possibly not permitted to access it.
        let available = cpu.block_remainder(source.address).max(minimum);
        let part = source.length.min(maximum).min(available);
        let input = &mut input[..part as usize];
        cpu.fetch_bytes(source.location(), input)?;
        let space = target.length.min(PART) as usize;
        let result = convert::<S, T>(input, &mut output[..space], is_strict);
        if result.written > 0 {
            cpu.store_bytes(target.location(), &output[..result.written])?;
            target.advance(cpu, result.written as u64);
            source.advance(cpu, result.read as u64);
            processed += result.read as u64;
        }
        minimum = 1;
        match result.stop {
            None => {}
            // The source continues. If the part contains no full character, the next
            // part must continue in the next block.
            Some(Stop::Incomplete) if part < source.length + result.read as u64 => {
                if result.read == 0 {
                    minimum = LONGEST_CHARACTER;
                }
            }
            Some(stop) => break stop as u8,
        }
    };
    Ok(())
}

/// Returns the number of characters in the next part of an operand. The part does not
/// go into a block of storage that comes after the last character of the operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the address of the first character.
/// - `length`: the number of bytes in the operand.
/// - `size`: the number of bytes in a character.
fn characters_in_part<A: Arch>(cpu: &Cpu<A>, address: u64, length: u64, size: u64) -> u64 {
    (cpu.block_remainder(address) / size).clamp(1, PART / size).min(length / size)
}

/// Reads one character from a buffer.
///
/// - `M`: the type of the character.
/// - `bytes`: the buffer.
/// - `index`: the number of the character.
#[inline(always)]
fn character<M: Operand>(bytes: &[u8], index: usize) -> usize {
    if M::SIZE == 1 {
        bytes[index].into()
    } else {
        usize::from(u16::from_be_bytes([bytes[2 * index], bytes[2 * index + 1]]))
    }
}

/// Writes one character to a buffer.
///
/// - `M`: the type of the character.
/// - `bytes`: the buffer.
/// - `index`: the number of the character.
/// - `value`: the character.
#[inline(always)]
fn write_character<M: Operand>(bytes: &mut [u8], index: usize, value: u64) {
    if M::SIZE == 1 {
        bytes[index] = value as u8;
    } else {
        bytes[2 * index..][..2].copy_from_slice(&(value as u16).to_be_bytes());
    }
}

/// A translation table in storage.
///
/// - `M`: the type of the table elements.
struct Table<M> {
    at: Location,
    /// The elements, if the table has 256 of them.
    copy: Option<[M; 256]>,
}

impl<M: Operand> Table<M> {
    /// Prepares a table.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `at`: the place of the table.
    /// - `is_short`: true if the table has 256 elements, and false for 65,536
    ///   elements. The CPU reads a short table one time only.
    fn new<A: Arch>(cpu: &mut Cpu<A>, at: Location, is_short: bool) -> Result<Self, Trap> {
        if !is_short {
            return Ok(Self { at, copy: None });
        }
        let mut bytes = [0; 512];
        for start in (0..256 * M::SIZE).step_by(256) {
            let part = &mut bytes[start as usize..][..256];
            cpu.fetch_bytes(cpu.after(at, start), part)?;
        }
        let element = |index| M::from_bits(character::<M>(&bytes, index) as u64);
        Ok(Self { at, copy: Some(std::array::from_fn(element)) })
    }

    /// Returns one element.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `index`: the number of the element.
    #[inline(always)]
    fn get<A: Arch>(&self, cpu: &mut Cpu<A>, index: usize) -> Result<M, Trap> {
        match &self.copy {
            Some(elements) => Ok(elements[index]),
            None => cpu.fetch(cpu.after(self.at, index as u64 * M::SIZE)),
        }
    }
}

/// `TROO`, `TROT`, `TRTO`, `TRTT`: replaces each character by the table element that
/// it selects, and writes the result to a different operand. It stops before a result
/// that is equal to the test character in register 0.
///
/// - `S`, `T`: the types of the source characters and the target characters.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the first of a pair: the address of the target, and
///   the length of the source. `r2` contains the address of the source. Register 1
///   contains the address of the table. The mask turns off the test character.
pub fn translate_characters<A: Arch, S: Operand, T: Operand>(
    cpu: &mut Cpu<A>,
    op: RrfC,
) -> Result<(), Trap> {
    let operand = LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    let (mut target, mut length) = (operand.location(), operand.length);
    cpu.require_alignment(length, S::SIZE)?;
    let mut source = cpu.register_operand(op.r2);
    let is_enhanced = cpu.instructions().has_facility(TRANSLATION_2_ENHANCEMENT);
    let stop = (!has_option(cpu, op.m3, TRANSLATION_2_ENHANCEMENT))
        .then(|| cpu.register::<T>(Register::new(0)).to_bits());

    cpu.psw.condition = 0;
    if length == 0 {
        return Ok(());
    }
    // The CPU ignores the low bits of the table address.
    let alignment = if S::SIZE == 2 && !is_enhanced { 0x1000 } else { 8 };
    let mut table = cpu.register_operand(Register::new(1));
    table.address &= !(alignment - 1);
    let table = Table::<T>::new(cpu, table, S::SIZE == 1)?;

    let (mut input, mut output) = ([0; PART as usize], [0; PART as usize]);
    let mut processed = 0;
    while length > 0 {
        if processed >= AMOUNT {
            cpu.psw.condition = 3;
            break;
        }
        let count =
            characters_in_part(cpu, source.address, length, S::SIZE).min(PART / T::SIZE) as usize;
        let input = &mut input[..count * S::SIZE as usize];
        cpu.fetch_bytes(source, input)?;
        let mut done = 0;
        while done < count {
            let result = table.get(cpu, character::<S>(input, done))?.to_bits();
            if stop == Some(result) {
                cpu.psw.condition = 1;
                break;
            }
            write_character::<T>(&mut output, done, result);
            done += 1;
        }
        if done > 0 {
            let (read, written) = (done as u64 * S::SIZE, done as u64 * T::SIZE);
            cpu.store_bytes(target, &output[..written as usize])?;
            target = cpu.after(target, written);
            source = cpu.after(source, read);
            length -= read;
            processed += read;
            cpu.set_address_register(op.r1, target.address);
            cpu.set_address_register(op.r1.next(), length);
            cpu.set_address_register(op.r2, source.address);
        }
        if cpu.psw.condition == 1 {
            break;
        }
    }
    Ok(())
}

/// `TRT`, `TRTR`: looks for the first byte that selects a table byte that is not zero.
/// It writes the address of the byte to register 1, and the table byte to
/// register 2.
///
/// - `REVERSE`: true to examine the bytes from right to left.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `a1` is the address of the first byte that the instruction
///   examines. `a2` is the address of the table.
pub fn translate_and_test<A: Arch, const REVERSE: bool>(
    cpu: &mut Cpu<A>,
    op: Ss,
) -> Result<(), Trap> {
    let (start, table) = (cpu.operand(op.a1), cpu.operand(op.a2));
    for offset in 0..op.length {
        // The instruction must not use a byte that it does not need. Thus examine
        // access to one byte at a time.
        let distance = if REVERSE { offset.wrapping_neg() } else { offset };
        let at = cpu.after(start, distance);
        let byte: u8 = cpu.fetch(at)?;
        let function: u8 = cpu.fetch(cpu.after(table, byte.into()))?;
        if function != 0 {
            let first = Register::new(1);
            // The high bits of the register that the instruction does not change.
            let kept = match cpu.psw.mode() {
                AddressMode::Bits24 => 0xFF00_0000,
                AddressMode::Bits31 if REVERSE => 0x8000_0000,
                _ => 0,
            };
            let high = cpu.register::<u64>(first) & kept;
            cpu.set_address_register(first, high | at.address);
            let second = Register::new(2);
            let others = cpu.register::<u32>(second) & 0xFFFF_FF00;
            cpu.set_register(second, others | u32::from(function));
            cpu.psw.condition = if offset + 1 == op.length { 2 } else { 1 };
            return Ok(());
        }
    }
    cpu.psw.condition = 0;
    Ok(())
}

/// `TRTE`, `TRTRE`: looks for the first character that selects a table element that is
/// not zero, and writes the element to `r2`.
///
/// - `REVERSE`: true to examine the characters from right to left.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the first of a pair: the address of the first
///   character to examine, and the length. Register 1 contains the address of the
///   table. The mask selects the size of the characters and of the table elements.
pub fn find_function<A: Arch, const REVERSE: bool>(cpu: &mut Cpu<A>, op: RrfC) -> Result<(), Trap> {
    let mask = op.m3.number();
    match (mask & 8 != 0, mask & 4 != 0) {
        (false, false) => find_function_of::<A, u8, u8, REVERSE>(cpu, op),
        (false, true) => find_function_of::<A, u8, u16, REVERSE>(cpu, op),
        (true, false) => find_function_of::<A, u16, u8, REVERSE>(cpu, op),
        (true, true) => find_function_of::<A, u16, u16, REVERSE>(cpu, op),
    }
}

/// Does the work of [`find_function`] for one size of characters and table elements.
///
/// - `S`, `T`: the types of the characters and of the table elements.
/// - `REVERSE`: true to examine the characters from right to left.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn find_function_of<A: Arch, S: Operand, T: Operand, const REVERSE: bool>(
    cpu: &mut Cpu<A>,
    op: RrfC,
) -> Result<(), Trap> {
    let LongOperand { mut address, mut length, .. } =
        LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?;
    cpu.require_alignment(length, S::SIZE)?;
    cpu.psw.condition = 0;
    if length == 0 {
        return Ok(());
    }
    // With the limit, a character above 255 does not select an element.
    let has_limit = op.m3.number() & 2 != 0;
    let table = cpu.register_operand(Register::new(1));
    let table = Table::<T>::new(cpu, table, S::SIZE == 1 || has_limit)?;

    let mut buffer = [0; PART as usize];
    let (mut function, mut processed) = (0, 0);
    while length > 0 && function == 0 {
        if processed >= AMOUNT {
            cpu.psw.condition = 3;
            break;
        }
        // From right to left, the part starts at its last character.
        let count = if REVERSE {
            let before = cpu.block_offset(address) / S::SIZE + 1;
            before.min(PART / S::SIZE).min(length / S::SIZE)
        } else {
            characters_in_part(cpu, address, length, S::SIZE)
        };
        let start = if REVERSE { address - (count - 1) * S::SIZE } else { address };
        let bytes = &mut buffer[..(count * S::SIZE) as usize];
        cpu.fetch_bytes(Space::from(op.r1).at(start), bytes)?;
        let mut done = 0;
        while done < count {
            let index = if REVERSE { count - 1 - done } else { done };
            let argument = character::<S>(bytes, index as usize);
            if argument < 256 || !has_limit {
                function = table.get(cpu, argument)?.to_bits();
                if function != 0 {
                    cpu.psw.condition = 1;
                    break;
                }
            }
            done += 1;
        }
        let bytes = done * S::SIZE;
        let distance = if REVERSE { bytes.wrapping_neg() } else { bytes };
        address = cpu.wrap(address.wrapping_add(distance));
        length -= bytes;
        processed += bytes;
        cpu.set_address_register(op.r1, address);
        cpu.set_address_register(op.r1.next(), length);
    }
    if cpu.psw.condition != 3 && op.r2 != op.r1 && op.r2 != op.r1.next() {
        cpu.set_address_register(op.r2, function);
    }
    Ok(())
}
