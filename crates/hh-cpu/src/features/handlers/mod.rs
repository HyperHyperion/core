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

//! Instruction handlers that more than one feature uses.
//!
//! A parameter such as `LONG` selects the size of the displacement. Thus the
//! same handler executes `TM` and `TMY`.

mod bits;
mod conditional;
mod double;
mod float;
mod long;
mod real_address;
mod reversed;
mod storage_key;
mod translation;

use crate::access::{Access, Overlap, Span};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Format, Register, RilB, Rr, Rs, Rsy, Rx, Si, Siy};
use crate::operand::{Extend, Operand, Word};
use crate::operation::{Outcome, compare_logical, sign_condition};
use crate::packed::Packed;
use crate::program::{ProgramCode, Trap};
use crate::psw::AddressMode;

pub use bits::{rotate, rotate_then_combine, rotate_then_insert, shift, shift_signed};
pub use conditional::{
    compare_and_branch, compare_and_trap, load_and_trap, load_on_condition, select,
    store_on_condition,
};
pub use double::{
    divide, divide_logical, divide_single, multiply, multiply_logical, multiply_long,
    multiply_registers,
};
pub use float::{load_float, store_float};
pub use long::{compare_long_extended, move_long_extended};
pub use real_address::{compare_and_swap_and_purge, load_real_address};
pub use reversed::{load_reversed, store_reversed};
pub use storage_key::{CONDITIONAL_KEY, KEY_MULTIPLE, update_key};
pub use translation::{
    convert_characters, find_function, translate_and_test, translate_characters,
};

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
    cpu.store(cpu.operand(op.a2), cpu.register::<M>(op.r1))
}

/// `STRL`, `STHRL`, `STGRL`: stores the low part of a register at a relative
/// address.
///
/// - `M`: the type that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_relative<A: Arch, M: Operand>(cpu: &mut Cpu<A>, op: RilB) -> Result<(), Trap> {
    let at = cpu.relative_operand(op.i2);
    cpu.require_alignment(at.address, M::SIZE)?;
    cpu.store(at, cpu.register::<M>(op.r1))
}

/// Does nothing. Some instructions only tell the CPU what the program does next. This
/// CPU does not use the information.
///
/// - `_cpu`: the CPU that executes the instruction.
/// - `_op`: the operands.
pub fn no_operation<A: Arch, F: Format>(_cpu: &mut Cpu<A>, _op: F) -> Result<(), Trap> {
    Ok(())
}

/// Returns the registers from `first` to `last`. Register 0 comes after
/// register 15.
///
/// - `first`, `last`: the registers.
pub fn registers(first: Register, last: Register) -> impl ExactSizeIterator<Item = Register> {
    let count = (last.number().wrapping_sub(first.number()) & 15) + 1;
    (0..count).map(move |offset| Register::new(first.number() + offset))
}

/// The registers that one instruction loads or stores: 16 elements or less.
pub type Multiple<W> = [<W as Word>::Integer; 16];

/// Reads values for the registers `r1` to `r3` from consecutive storage. The elements after
/// the last register are zero.
///
/// - `W`: the part of each register that the instruction loads.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
pub fn fetch_multiple<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<Multiple<W>, Trap> {
    let mut values: Multiple<W> = [W::Integer::default(); 16];
    let used = &mut values[..registers(op.r1, op.r3).len()];
    let length = size_of_val(used);
    let span = cpu.span(cpu.operand(op.a2), length as u64, Access::Fetch)?;
    if let Some(address) = span.in_one_block(length as u64) {
        cpu.storage().load_all(address, used)?;
    } else {
        let mut bytes = [0; 16 * 8];
        cpu.read_span(span, &mut bytes[..length])?;
        for (value, part) in used.iter_mut().zip(bytes.chunks_exact(W::SIZE as usize)) {
            let bits = part.iter().fold(0, |bits, &byte| bits << 8 | u64::from(byte));
            *value = W::from_bits(bits).to_integer();
        }
    }
    Ok(values)
}

/// Loads values for the registers `r1` to `r3` from consecutive storage. If an exception
/// occurs, no register changes.
///
/// - `W`, `cpu`, `op`: see [`fetch_multiple`].
/// - `write`: changes the value of one register.
#[inline(always)]
pub fn get_multiple<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
    write: impl Fn(&mut Cpu<A>, Register, W),
) -> Result<(), Trap> {
    let values = fetch_multiple::<A, W, LONG>(cpu, op)?;
    for (register, value) in registers(op.r1, op.r3).zip(values) {
        write(cpu, register, W::from_bits(value.into()));
    }
    Ok(())
}

/// Stores values for the registers `r1` to `r3` in consecutive storage.
///
/// - `W`: the part of each register that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `read`: returns the value of one register.
#[inline(always)]
pub fn put_multiple<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
    read: impl Fn(&Cpu<A>, Register) -> W,
) -> Result<(), Trap> {
    let length = registers(op.r1, op.r3).len() as u64 * W::SIZE;
    let span = cpu.span(cpu.operand(op.a2), length, Access::Store)?;
    if let Some(address) = span.in_one_block(length) {
        let values = registers(op.r1, op.r3).map(|register| read(cpu, register).to_integer());
        return Ok(cpu.storage().store_all(address, values)?);
    }
    let mut bytes = [0; 16 * 8];
    let size = W::SIZE as usize;
    for (register, part) in registers(op.r1, op.r3).zip(bytes.chunks_exact_mut(size)) {
        part.copy_from_slice(&read(cpu, register).to_bits().to_be_bytes()[8 - size..]);
    }
    cpu.write_span(span, &bytes[..length as usize])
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
    get_multiple::<A, W, LONG>(cpu, op, Cpu::set_register)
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
    put_multiple::<A, W, LONG>(cpu, op, Cpu::register)
}

/// Returns the place of each byte that the mask selects, from left to right, as
/// the number of register bits to its right.
///
/// - `HIGH`: true for the high half of a 64-bit register.
/// - `mask`: four bits. The high bit selects the left byte of a word.
fn selected_shifts<const HIGH: bool>(mask: Register) -> impl Iterator<Item = u32> {
    let half = if HIGH { 32 } else { 0 };
    (0..4).filter(move |byte| mask.number() & 8 >> byte != 0).map(move |byte| half + 24 - 8 * byte)
}

/// Reads the register bytes that the mask selects. It returns them with their
/// number.
///
/// - `HIGH`: true for the high half of a 64-bit register.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `mask`: four bits. The high bit selects the left byte of a word.
fn selected_bytes<A: Arch, const HIGH: bool>(
    cpu: &Cpu<A>,
    register: Register,
    mask: Register,
) -> ([u8; 4], usize) {
    let value: u64 = cpu.register(register);
    let mut bytes = [0; 4];
    let mut length = 0;
    for shift in selected_shifts::<HIGH>(mask) {
        bytes[length] = (value >> shift) as u8;
        length += 1;
    }
    (bytes, length)
}

/// `ICM`, `ICMY`, `ICMH`: loads bytes into the register bytes that the mask
/// selects.
///
/// - `HIGH`: true for the high half of a 64-bit register.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
pub fn insert_characters_under_mask<A: Arch, const LONG: bool, const HIGH: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let mut bytes = [0; 4];
    let length = selected_shifts::<HIGH>(op.r3).count();
    // If the mask is zero, the CPU examines access to one byte.
    cpu.fetch_bytes(cpu.operand(op.a2), &mut bytes[..length.max(1)])?;
    bytes[length..].fill(0);

    let mut value: u64 = cpu.register(op.r1);
    for (shift, &byte) in selected_shifts::<HIGH>(op.r3).zip(&bytes) {
        value = value & !(0xFF << shift) | u64::from(byte) << shift;
    }
    cpu.set_register(op.r1, value);
    cpu.psw.condition = sign_condition(u32::from_be_bytes(bytes));
    Ok(())
}

/// `STCM`, `STCMY`, `STCMH`: stores the register bytes that the mask selects.
///
/// - `HIGH`: true for the high half of a 64-bit register.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
pub fn store_characters_under_mask<A: Arch, const LONG: bool, const HIGH: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let (bytes, length) = selected_bytes::<A, HIGH>(cpu, op.r1, op.r3);
    if length == 0 {
        return Ok(());
    }
    cpu.store_bytes(cpu.operand(op.a2), &bytes[..length])
}

/// `CLM`, `CLMY`, `CLMH`: compares the register bytes that the mask selects with
/// bytes in storage.
///
/// - `HIGH`: true for the high half of a 64-bit register.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
pub fn compare_characters_under_mask<A: Arch, const LONG: bool, const HIGH: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let (first, length) = selected_bytes::<A, HIGH>(cpu, op.r1, op.r3);
    let mut second = [0; 4];
    // If the mask is zero, the CPU examines access to one byte.
    cpu.fetch_bytes(cpu.operand(op.a2), &mut second[..length.max(1)])?;
    cpu.psw.condition = compare_logical(&first[..length], &second[..length]);
    Ok(())
}

/// `CS`, `CSY`, `CSG`: replaces a storage operand if it is equal to the first
/// operand. Otherwise, the instruction loads the storage operand.
///
/// - `W`: the type of the operands.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_and_swap<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let expected: W = cpu.register(op.r1);
    let old = cpu.compare_and_swap(cpu.operand(op.a2), expected, cpu.register(op.r3))?;
    cpu.psw.condition = u8::from(old != expected);
    if old != expected {
        cpu.set_register(op.r1, old);
    }
    Ok(())
}

/// `CDS`, `CDSY`: does the function of `CS` with two pairs of 32-bit registers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_double_and_swap<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    cpu.require_even(op.r1)?;
    cpu.require_even(op.r3)?;
    let expected = cpu.pair(op.r1);
    let old = cpu.compare_and_swap(cpu.operand(op.a2), expected, cpu.pair(op.r3))?;
    cpu.psw.condition = u8::from(old != expected);
    if old != expected {
        cpu.set_pair(op.r1, old);
    }
    Ok(())
}

/// Makes a handler that adds an immediate byte to a storage operand as one
/// interlocked operation: `ASI`, `ALSI` and others.
///
/// - `W`: the type of the storage operand.
/// - `operation`: calculates the new operand from the old operand and the byte.
pub fn change_storage<A: Arch, W: Word>(
    operation: impl Fn(W, W) -> Outcome<W> + Copy + 'static,
) -> impl crate::Handler<A, Siy>
where
    i8: Extend<W>,
{
    move |cpu: &mut Cpu<A>, op: Siy| {
        let second = (op.i2 as i8).extend();
        let old = cpu.change(cpu.operand(op.a1), |old| operation(old, second).value)?;
        cpu.complete(operation(old, second))
    }
}

/// Makes a handler that loads a storage operand, and changes it as one interlocked
/// operation: `LAA`, `LAN` and others.
///
/// - `W`: the type of the operands.
/// - `operation`: calculates the new storage operand from the old storage operand
///   and the third operand.
pub fn load_and_change<A: Arch, W: Word>(
    operation: impl Fn(W, W) -> Outcome<W> + Copy + 'static,
) -> impl crate::Handler<A, Rsy> {
    move |cpu: &mut Cpu<A>, op: Rsy| {
        let at = cpu.operand(op.a2);
        cpu.require_alignment(at.address, W::SIZE)?;
        let third: W = cpu.register(op.r3);
        let old = cpu.change(at, |old| operation(old, third).value)?;
        cpu.set_register(op.r1, old);
        cpu.complete(operation(old, third))
    }
}

/// `CVB`, `CVBY`, `CVBG`: changes a packed decimal number into a binary number.
///
/// - `W`: the type of the result. The storage operand has two times its size.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn convert_to_binary<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    let length = 2 * W::SIZE;
    let span = cpu.span(cpu.operand(op.a2), length, Access::Fetch)?;
    let exact = i128::from(Packed::from_bits(cpu.read_integer(span, length)?)?);
    let value = W::from_bits(exact as u64);
    let fits = i128::from(value.to_signed()) == exact;
    // The 32-bit instructions load the low part of a number that does not fit.
    if fits || W::SIZE == 4 {
        cpu.set_register(op.r1, value);
    }
    if fits { Ok(()) } else { Err(ProgramCode::FIXED_POINT_DIVIDE.into()) }
}

/// `CVD`, `CVDY`, `CVDG`: changes a binary number into a packed decimal number.
///
/// - `W`: the type of the number. The storage operand has two times its size.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn convert_to_decimal<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    let mut bytes = [0; 16];
    let bytes = &mut bytes[..2 * W::SIZE as usize];
    Packed::from(cpu.register::<W>(op.r1).to_signed()).write(bytes);
    cpu.store_bytes(cpu.operand(op.a2), bytes)
}

/// Adds an increment to an index register. It returns true if the sum is high.
///
/// The increment is in `r3`. If `r3` is even, the next register contains the
/// limit. Otherwise, `r3` contains both.
///
/// - `W`: the part of each register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `r1`: the index register.
/// - `r3`: the increment register.
#[inline(always)]
pub fn advance_index<A: Arch, W: Word>(cpu: &mut Cpu<A>, r1: Register, r3: Register) -> bool {
    // The limit can be in the index register. Thus read it first.
    let limit = cpu.register::<W>(Register::new(r3.number() | 1));
    let (sum, _) = cpu.register::<W>(r1).carrying_add(cpu.register(r3));
    cpu.set_register(r1, sum);
    sum.to_signed() > limit.to_signed()
}

/// `BXH`, `BXLE`, `BXHG`, `BXLEG`: adds an increment to an index, and branches on
/// the result of a comparison with a limit.
///
/// - `W`: the part of each register that the instruction uses.
/// - `HIGH`: true to branch if the index is high. Otherwise, the instruction
///   branches if the index is low or equal.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn branch_on_index<A: Arch, W: Word, const LONG: bool, const HIGH: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    let target = cpu.address(op.a2);
    if advance_index::<A, W>(cpu, op.r1, op.r3) == HIGH {
        cpu.branch(target);
    }
    Ok(())
}

/// `LCTL`, `LCTLG`: loads control registers from consecutive storage.
///
/// - `W`: the part of each register that the instruction loads.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_control<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.require_alignment(cpu.address(op.a2), W::SIZE)?;
    get_multiple::<A, W, LONG>(cpu, op, Cpu::set_control_register)
}

/// `STCTL`, `STCTG`: stores control registers in consecutive storage.
///
/// - `W`: the part of each register that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_control<A: Arch, W: Word, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rs<LONG>,
) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    cpu.require_alignment(cpu.address(op.a2), W::SIZE)?;
    put_multiple::<A, W, LONG>(cpu, op, Cpu::control_register)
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
    let (value, _) = cpu.register::<W>(register).carrying_add(W::from_bits(u64::MAX));
    cpu.set_register(register, value);
    value != W::default()
}

/// Returns the branch address in a register, or `None` for register 0.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
pub fn branch_address<A: Arch>(cpu: &Cpu<A>, register: Register) -> Option<u64> {
    (register.index() != 0).then(|| cpu.register(register))
}

/// `BCTR`, `BCTGR`: subtracts one from a register, and branches if the result is not
/// zero. If the second operand is register 0, it does not branch.
///
/// - `W`: the part of the register that the instruction uses.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn branch_on_count_register<A: Arch, W: Word, const EXTENDED: bool>(
    cpu: &mut Cpu<A>,
    op: Rr<EXTENDED>,
) -> Result<(), Trap> {
    let target = branch_address(cpu, op.r2);
    if let (true, Some(target)) = (count_down::<A, W>(cpu, op.r1), target) {
        cpu.branch(target);
    }
    Ok(())
}

/// Returns true if the mask selects the current condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `mask`: four bits. The high bit selects condition code 0.
#[inline(always)]
pub fn is_selected<A: Arch>(cpu: &Cpu<A>, mask: Register) -> bool {
    selects(mask, cpu.psw.condition)
}

/// Returns true if a mask selects a condition code.
///
/// - `mask`: four bits. The high bit selects condition code 0.
/// - `condition`: the condition code.
#[inline(always)]
pub fn selects(mask: Register, condition: u8) -> bool {
    mask.number() << condition & 8 != 0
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
        let old = cpu.update(cpu.operand(op.a1), |byte| change(byte, op.i2))?;
        cpu.psw.condition = u8::from(change(old, op.i2) != 0);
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
    cpu.store(cpu.operand(op.a1), op.i2)
}

/// `CLI`, `CLIY`: compares a byte in storage with the immediate byte.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_immediate<A: Arch, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Si<LONG>,
) -> Result<(), Trap> {
    let byte = cpu.fetch::<u8>(cpu.operand(op.a1))?;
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
    let selected = cpu.fetch::<u8>(cpu.operand(op.a1))? & op.i2;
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

/// Copies bytes, one at a time from left to right, after the CPU examined access to them.
/// Thus an operand that overlaps can copy its first byte to all others.
///
/// - `MAXIMUM`: the maximum number of bytes.
/// - `cpu`: the CPU that executes the instruction.
/// - `to`, `from`: the places of the operands.
/// - `length`: the number of bytes.
#[inline(always)]
pub fn copy_left_to_right<A: Arch, const MAXIMUM: usize>(
    cpu: &Cpu<A>,
    to: Span,
    from: Span,
    length: u64,
) -> Result<(), Trap> {
    let overlap = Overlap::new(&to, &from, length);
    if overlap == Overlap::None
        && let (Some(to), Some(from)) = (to.in_one_block(length), from.in_one_block(length))
    {
        return Ok(cpu.storage().copy(to, from, length as usize)?);
    }
    let mut buffer = [0; MAXIMUM];
    let bytes = &mut buffer[..length as usize];
    match overlap {
        Overlap::None => cpu.read_span(from, bytes)?,
        Overlap::Irregular => {
            let storage = cpu.storage();
            for offset in 0..length {
                storage.store::<u8>(to.at(offset), storage.load(from.at(offset))?)?;
            }
            return Ok(());
        }
        Overlap::Distance(distance) => {
            // The result contains the bytes before the target again and again.
            let mut filled = distance as usize;
            cpu.read_span(from, &mut bytes[..filled])?;
            while filled < bytes.len() {
                let count = filled.min(bytes.len() - filled);
                bytes.copy_within(..count, filled);
                filled += count;
            }
        }
    }
    cpu.write_span(to, bytes)
}
