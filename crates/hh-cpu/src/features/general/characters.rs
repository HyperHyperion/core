// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT \& CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions for character operands of 256 bytes or less.

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::features::handlers::insert_byte;
use crate::format::{Register, Ss};
use crate::instruction_set::Opcode::One;
use crate::instruction_set::{Handler, Installer};
use crate::operation::compare_logical;
use crate::program::Trap;
use crate::psw::AddressMode;

/// Adds the instructions of this module.
///
/// - `set`: the installer.
pub(super) fn install<A: Arch>(set: &mut Installer<A>) {
    set.add(One(0xD2), "MVC", move_characters);
    set.add(One(0xD1), "MVN", move_bits::<A, 0x0F>);
    set.add(One(0xD3), "MVZ", move_bits::<A, 0xF0>);
    set.add(One(0xE8), "MVCIN", move_inverse);
    set.add(One(0xD5), "CLC", compare_characters);
    set.add(One(0xD4), "NC", change_characters(|first, second| first & second));
    set.add(One(0xD6), "OC", change_characters(|first, second| first | second));
    set.add(One(0xD7), "XC", change_characters(|first, second| first ^ second));
    set.add(One(0xDC), "TR", translate);
    set.add(One(0xDD), "TRT", translate_and_test);
}

/// `MVC`: copies bytes, one at a time from left to right. Thus an operand that
/// overlaps can copy its first byte to all others.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn move_characters<A: Arch>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let from = cpu.span(cpu.address(op.a2), op.length, Access::Fetch)?;
    let to = cpu.span(cpu.address(op.a1), op.length, Access::Store)?;
    for offset in 0..op.length {
        let byte: u8 = cpu.storage().load(from.at(offset))?;
        cpu.storage().store(to.at(offset), byte)?;
    }
    Ok(())
}

/// Changes the bytes of the first operand, one at a time from left to right. It
/// returns a byte with each bit that is one in one or more of the new bytes.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `change`: calculates a byte of the first operand from the two bytes.
#[inline(always)]
fn combine<A: Arch>(cpu: &mut Cpu<A>, op: Ss, change: impl Fn(u8, u8) -> u8) -> Result<u8, Trap> {
    let second = cpu.span(cpu.address(op.a2), op.length, Access::Fetch)?;
    let first = cpu.span(cpu.address(op.a1), op.length, Access::Store)?;
    let storage = cpu.storage();
    let mut all = 0;
    for offset in 0..op.length {
        let byte = change(storage.load(first.at(offset))?, storage.load(second.at(offset))?);
        storage.store(first.at(offset), byte)?;
        all |= byte;
    }
    Ok(all)
}

/// Makes a handler for `NC`, `OC` or `XC`.
///
/// - `change`: calculates a byte of the first operand from the two bytes.
fn change_characters<A: Arch>(
    change: impl Fn(u8, u8) -> u8 + Copy + 'static,
) -> impl Handler<A, Ss> {
    move |cpu: &mut Cpu<A>, op: Ss| {
        cpu.psw.condition = u8::from(combine(cpu, op, change)? != 0);
        Ok(())
    }
}

/// `MVN`, `MVZ`: moves a part of each byte. The condition code does not change.
///
/// - `MASK`: the bits that the instruction moves.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn move_bits<A: Arch, const MASK: u8>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    combine(cpu, op, |first, second| first & !MASK | second & MASK)?;
    Ok(())
}

/// `MVCIN`: copies bytes in the opposite sequence.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `a2` is the address of the last byte of the source.
fn move_inverse<A: Arch>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let start = cpu.wrap(cpu.address(op.a2).wrapping_sub(op.length - 1));
    let mut buffer = [0; 256];
    let bytes = &mut buffer[..op.length as usize];
    cpu.fetch_bytes(start, bytes)?;
    bytes.reverse();
    cpu.store_bytes(cpu.address(op.a1), bytes)
}

/// `TR`: replaces each byte by the table byte that it selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `a2` is the address of the table.
fn translate<A: Arch>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let mut buffer = [0; 256];
    let bytes = &mut buffer[..op.length as usize];
    cpu.fetch_bytes(cpu.address(op.a1), bytes)?;
    let target = cpu.span(cpu.address(op.a1), op.length, Access::Store)?;

    // The program can have a table that contains only the necessary bytes. Thus
    // examine access only from the lowest to the highest of them.
    let (low, high) =
        bytes.iter().fold((u8::MAX, 0), |(low, high), &byte| (byte.min(low), byte.max(high)));
    let start = cpu.wrap(cpu.address(op.a2).wrapping_add(low.into()));
    let table = cpu.span(start, u64::from(high - low) + 1, Access::Fetch)?;
    for (offset, &byte) in (0..).zip(&*bytes) {
        // Load after the store of the byte before, because the operand and the
        // table can overlap.
        let result: u8 = cpu.storage().load(table.at((byte - low).into()))?;
        cpu.storage().store(target.at(offset), result)?;
    }
    Ok(())
}

/// `TRT`: looks for the first byte that selects a table byte that is not zero. It
/// writes the address of the byte to register 1, and the table byte to
/// register 2.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `a2` is the address of the table.
fn translate_and_test<A: Arch>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let (start, table) = (cpu.address(op.a1), cpu.address(op.a2));
    for offset in 0..op.length {
        // The instruction must not use a byte that it does not need. Thus examine
        // access to one byte at a time.
        let address = cpu.wrap(start + offset);
        let byte: u8 = cpu.fetch(address)?;
        let function: u8 = cpu.fetch(cpu.wrap(table + u64::from(byte)))?;
        if function != 0 {
            let first = Register::new(1);
            if cpu.psw.mode() == AddressMode::Bits24 {
                let high = cpu.register::<u32>(first) & 0xFF00_0000;
                cpu.set_register(first, high | address as u32);
            } else {
                cpu.set_address_register(first, address);
            }
            let second = Register::new(2);
            cpu.set_register(second, insert_byte(cpu.register::<u32>(second), function.into()));
            cpu.psw.condition = if offset + 1 == op.length { 2 } else { 1 };
            return Ok(());
        }
    }
    cpu.psw.condition = 0;
    Ok(())
}

/// `CLC`: compares bytes from left to right.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn compare_characters<A: Arch>(cpu: &mut Cpu<A>, op: Ss) -> Result<(), Trap> {
    let first = cpu.span(cpu.address(op.a1), op.length, Access::Fetch)?;
    let second = cpu.span(cpu.address(op.a2), op.length, Access::Fetch)?;
    cpu.psw.condition = 0;
    for offset in 0..op.length {
        let bytes: (u8, u8) =
            (cpu.storage().load(first.at(offset))?, cpu.storage().load(second.at(offset))?);
        if bytes.0 != bytes.1 {
            cpu.psw.condition = compare_logical(bytes.0, bytes.1);
            break;
        }
    }
    Ok(())
}
