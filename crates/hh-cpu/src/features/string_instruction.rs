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

//! Instructions for strings that end with a special byte.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::operation::compare_logical;
use crate::program::{ProgramCode, Trap};
use crate::search::{find, find_pair};
use crate::space::Space;

/// Instructions for strings that end with a special byte.
#[derive(Clone, Copy, Debug)]
pub struct StringInstruction;

impl<A: Arch> Feature<A> for StringInstruction {
    fn name(&self) -> &'static str {
        "string-instruction"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB255), "MVST", move_string);
        set.add(Two(0xB25D), "CLST", compare_string);
        set.add(Two(0xB25E), "SRST", search_string);
    }
}

/// Returns the special byte: the low byte of register 0. The other bits of the
/// low half must be zero.
///
/// - `cpu`: the CPU that executes the instruction.
fn special_byte<A: Arch>(cpu: &Cpu<A>) -> Result<u8, Trap> {
    let bits: u32 = cpu.register(Register::new(0));
    u8::try_from(bits).map_err(|_| ProgramCode::SPECIFICATION.into())
}

/// The size of a page. An instruction usually stops at the end of a page.
const PAGE_SIZE: u64 = 0x1000;
/// The smallest number of bytes that `SRST` and `CLST` process before they stop.
const MINIMUM_AMOUNT: u64 = 256;

/// Returns the number of bytes that an instruction processes before it stops with
/// condition code 3. It is the distance to the nearest end of a page. Hyperion uses
/// the same number, and its tests examine it.
///
/// - `addresses`: the start addresses of the strings.
/// - `minimum`: the smallest permitted number.
fn amount<const N: usize>(addresses: [u64; N], minimum: u64) -> u64 {
    let distances = addresses.map(|address| PAGE_SIZE - address % PAGE_SIZE);
    distances.into_iter().fold(PAGE_SIZE, u64::min).max(minimum)
}

/// Returns the length of the next part of a string, 1 to 256 bytes. The part does
/// not go across the end of a storage block. Thus the CPU does not access a block
/// that comes after the end of the string.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the address of the part.
fn string_part<A: Arch>(cpu: &Cpu<A>, address: u64) -> u64 {
    cpu.block_remainder(address).min(256)
}

/// `SRST`: looks for the special byte in the storage from `r2` up to, but not
/// including, `r1`.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn search_string<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let special = special_byte(cpu)?;
    let (end, mut address) = (cpu.address_register(op.r1), cpu.address_register(op.r2));
    let mut buffer = [0; 256];
    let mut remaining = amount([address], MINIMUM_AMOUNT);
    while remaining > 0 {
        if address == end {
            cpu.psw.condition = 2;
            return Ok(());
        }
        // The end can have a lower address. The string then wraps to address zero.
        let length = cpu.wrap(end.wrapping_sub(address)).min(remaining);
        let part = string_part(cpu, address).min(length);
        let bytes = &mut buffer[..part as usize];
        cpu.fetch_bytes(Space::from(op.r2).at(address), bytes)?;
        if let Some(offset) = find(bytes, |byte| byte == special) {
            cpu.set_address_register(op.r1, address + offset as u64);
            cpu.psw.condition = 1;
            return Ok(());
        }
        address = cpu.wrap(address.wrapping_add(part));
        remaining -= part;
    }
    cpu.set_address_register(op.r2, address);
    cpu.psw.condition = 3;
    Ok(())
}

/// `CLST`: compares two strings. A string that ends before the other string is
/// low.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn compare_string<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let special = special_byte(cpu)?;
    let (mut first, mut second) = (cpu.register_operand(op.r1), cpu.register_operand(op.r2));
    let mut buffers = [[0; 256]; 2];
    let mut remaining = amount([first.address, second.address], MINIMUM_AMOUNT);
    let mut condition = 3;
    while remaining > 0 {
        let part =
            string_part(cpu, first.address).min(string_part(cpu, second.address)).min(remaining);
        let [a, b] = buffers.each_mut().map(|buffer| &mut buffer[..part as usize]);
        cpu.fetch_bytes(first, a)?;
        cpu.fetch_bytes(second, b)?;
        let end = find_pair(a, b, |a, b| (a != b) | (a == special));
        let count = end.map_or(part, |offset| offset as u64);
        first = cpu.after(first, count);
        second = cpu.after(second, count);
        if let Some(offset) = end {
            // The special byte is lower than all other bytes.
            let order = |byte: u8| (byte != special, byte);
            condition = compare_logical(order(a[offset]), order(b[offset]));
            if condition == 0 {
                // The registers do not change if the strings are equal.
                cpu.psw.condition = 0;
                return Ok(());
            }
            break;
        }
        remaining -= part;
    }
    cpu.set_address_register(op.r1, first.address);
    cpu.set_address_register(op.r2, second.address);
    cpu.psw.condition = condition;
    Ok(())
}

/// `MVST`: moves a string, with its special byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn move_string<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let special = special_byte(cpu)?;
    let (mut target, mut source) = (cpu.register_operand(op.r1), cpu.register_operand(op.r2));
    let mut buffer = [0; 256];
    let mut remaining = amount([target.address, source.address], 1);
    while remaining > 0 {
        let part =
            string_part(cpu, target.address).min(string_part(cpu, source.address)).min(remaining);
        let bytes = &mut buffer[..part as usize];
        cpu.fetch_bytes(source, bytes)?;
        if let Some(offset) = find(bytes, |byte| byte == special) {
            cpu.store_bytes(target, &bytes[..=offset])?;
            cpu.set_address_register(op.r1, target.address + offset as u64);
            cpu.psw.condition = 1;
            return Ok(());
        }
        cpu.store_bytes(target, bytes)?;
        target = cpu.after(target, part);
        source = cpu.after(source, part);
        remaining -= part;
    }
    cpu.set_address_register(op.r1, target.address);
    cpu.set_address_register(op.r2, source.address);
    cpu.psw.condition = 3;
    Ok(())
}
