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

//! Instruction handlers that more than one feature uses.
//!
//! A parameter such as `LONG` selects the size of the displacement. Thus the
//! same handler executes `TM` and `TMY`.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rs, Rx, Si};
use crate::operand::{Extend, Operand, Word};
use crate::operation::compare_logical;
use crate::program::Trap;
use crate::psw::AddressMode;

/// `LA`, `LAY`: writes the operand address to a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_address<A: Arch, const LONG: bool>(cpu: &mut Cpu<A>, op: Rx<LONG>) -> Result<(), Trap> {
    cpu.set_address_register(op.r1, cpu.address(op.a2));
    Ok(())
}

/// `ST`, `STH`, `STC` and others: stores the low part of a register.
///
/// - `M`: the type that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store<A: Arch, M: Operand, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    cpu.store(cpu.address(op.a2), cpu.register::<M>(op.r1))
}

/// Returns the number of registers from `first` to `last`. Register 0 comes
/// after register 15.
///
/// - `first`, `last`: the registers.
fn register_count(first: Register, last: Register) -> u64 {
    u64::from(last.number().wrapping_sub(first.number()) & 15) + 1
}

/// `LM`, `LMG` and others: loads registers from consecutive storage.
///
/// - `W`: the part of each register that the instruction loads.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_multiple<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let mut bytes = [0; 16 * 8];
    let length = (register_count(op.r1, op.r3) * W::SIZE) as usize;
    // Read all of the operand first. Thus an exception changes no register.
    cpu.fetch_bytes(cpu.address(op.a2), &mut bytes[..length])?;
    let mut register = op.r1;
    for part in bytes[..length].chunks_exact(W::SIZE as usize) {
        let bits = part.iter().fold(0, |bits, &byte| bits << 8 | u64::from(byte));
        cpu.set_register(register, W::from_register(bits));
        register = register.next();
    }
    Ok(())
}

/// `STM`, `STMG` and others: stores registers in consecutive storage.
///
/// - `W`: the part of each register that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_multiple<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let mut bytes = [0; 16 * 8];
    let length = (register_count(op.r1, op.r3) * W::SIZE) as usize;
    let mut register = op.r1;
    for part in bytes[..length].chunks_exact_mut(W::SIZE as usize) {
        let bits = cpu.register::<W>(register).to_bits().to_be_bytes();
        part.copy_from_slice(&bits[8 - W::SIZE as usize..]);
        register = register.next();
    }
    cpu.store_bytes(cpu.address(op.a2), &bytes[..length])
}

/// `BCT`, `BCTG`: subtracts one from a register, and branches if the result is
/// not zero.
///
/// - `W`: the part of the register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn branch_on_count<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    let target = cpu.address(op.a2);
    if count_down::<A, W>(cpu, op.r1) {
        cpu.branch(target);
    }
    Ok(())
}

/// Subtracts one from a register. It returns true if the result is not zero.
///
/// - `W`: the part of the register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
pub fn count_down<A: Arch, W: Word>(cpu: &mut Cpu<A>, register: Register) -> bool {
    let (value, _) = cpu.register::<W>(register).carrying_add(W::from_register(u64::MAX));
    cpu.set_register(register, value);
    value != W::default()
}

/// Returns true if the mask selects the current condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `mask`: four bits. The high bit selects condition code 0.
#[inline(always)]
pub fn is_selected<A: Arch>(cpu: &Cpu<A>, mask: Register) -> bool {
    mask.number() << cpu.psw.condition & 8 != 0
}

/// Writes the return address of a branch to a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
pub fn save_return_address<A: Arch>(cpu: &mut Cpu<A>, register: Register) {
    let mode = match cpu.psw.mode() {
        AddressMode::Bits31 => 0x8000_0000,
        AddressMode::Bits24 | AddressMode::Bits64 => 0,
    };
    cpu.set_address_register(register, cpu.psw.address | mode);
}

/// `NI`, `OI`, `XI` and others: changes one byte in storage.
///
/// - `change`: calculates the new byte from the storage byte and the immediate
///   byte.
pub fn change_byte<A: Arch, const LONG: bool>(
    change: impl Fn(u8, u8) -> u8 + Copy + 'static,
) -> impl crate::Handler<A, Si<LONG>> {
    move |cpu: &mut Cpu<A>, op: Si<LONG>| {
        let result = cpu.update(cpu.address(op.a1), |byte| change(byte, op.i2))?;
        cpu.psw.condition = u8::from(result != 0);
        Ok(())
    }
}

/// `MVI`, `MVIY`: stores the immediate byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn move_immediate<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Si<LONG>,
) -> Result<(), Trap> {
    cpu.store(cpu.address(op.a1), op.i2)
}

/// `CLI`, `CLIY`: compares a byte in storage with the immediate byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_immediate<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Si<LONG>,
) -> Result<(), Trap> {
    let byte = cpu.fetch::<u8>(cpu.address(op.a1))?;
    cpu.psw.condition = compare_logical(byte, op.i2);
    Ok(())
}

/// `TM`, `TMY`: examines the bits that the immediate byte selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn test_under_mask<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Si<LONG>,
) -> Result<(), Trap> {
    let selected = cpu.fetch::<u8>(cpu.address(op.a1))? & op.i2;
    // Zero comes first: if the mask is zero, the condition code is zero.
    cpu.psw.condition = match selected {
        0 => 0,
        all if all == op.i2 => 3,
        _ => 1,
    };
    Ok(())
}

/// Multiplies signed numbers, and ignores an overflow.
///
/// - `a`, `b`: the numbers.
#[inline(always)]
pub fn multiply_single<W: Word>(a: W, b: W) -> W {
    a.multiply(b)
}

/// Inserts a byte into the low bits of a number.
///
/// - `a`: the number.
/// - `b`: the byte, with zeros on the left.
#[inline(always)]
pub fn insert_byte<W: Word>(a: W, b: W) -> W
where
    u8: Extend<W>,
{
    a.and(0xFFu8.extend().not()).or(b)
}
