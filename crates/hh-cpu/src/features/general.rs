// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT \& CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Translated to Rust from general1.c, general2.c and control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The basic instructions that all architectures have.
//!
//! This version does not contain all of them. Each instruction that is missing
//! causes an operation exception.

use super::handlers::{
    branch_on_count, change_byte, compare_immediate, count_down, insert_byte, is_selected,
    load_address, load_multiple, move_immediate, save_return_address, store, store_multiple,
    test_under_mask,
};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{I, Register, Rr, Rre, Rs, Rx, S, Ss};
use crate::instruction_set::Opcode::{One, Two};
use crate::instruction_set::{Handler, Installer};
use crate::operation::{
    add, add_logical, and, calculate, compare, compare_logical, load, load_and_test,
    load_complement, load_negative, load_positive, or, replace, sign_condition, signed, subtract,
    subtract_logical, test, xor,
};
use crate::program::{ProgramCode, Trap};
use crate::psw::{AddressMode, Psw};

/// The basic instructions that all architectures have.
#[derive(Clone, Copy, Debug)]
pub struct General;

/// A register format, in this feature always with two bytes.
type Registers = Rr<false>;
/// A register and a storage operand with a 12-bit displacement.
type Storage = Rx<false>;
/// Two registers and a storage operand with a 12-bit displacement.
type Shift = Rs<false>;

impl<A: Arch> Feature<A> for General {
    fn name(&self) -> &'static str {
        "general"
    }

    fn install(&self, set: &mut Installer<A>) {
        // Loads and stores.
        set.add(One(0x18), "LR", load::<A, Registers, u32, u32>());
        set.add(One(0x58), "L", load::<A, Storage, u32, u32>());
        set.add(One(0x48), "LH", load::<A, Storage, u32, i16>());
        set.add(One(0x43), "IC", replace::<A, Storage, u32, u8>(insert_byte));
        set.add(One(0x41), "LA", load_address::<A, false>);
        set.add(One(0x50), "ST", store::<A, u32, false>);
        set.add(One(0x40), "STH", store::<A, u16, false>);
        set.add(One(0x42), "STC", store::<A, u8, false>);
        set.add(One(0x98), "LM", load_multiple::<A, u32, false>);
        set.add(One(0x90), "STM", store_multiple::<A, u32, false>);
        set.add(One(0xBF), "ICM", insert_characters_under_mask);
        set.add(One(0xBE), "STCM", store_characters_under_mask);

        // Arithmetic.
        set.add(One(0x12), "LTR", calculate::<A, Registers, u32, u32>(load_and_test));
        set.add(One(0x13), "LCR", calculate::<A, Registers, u32, u32>(load_complement));
        set.add(One(0x10), "LPR", calculate::<A, Registers, u32, u32>(load_positive));
        set.add(One(0x11), "LNR", calculate::<A, Registers, u32, u32>(load_negative));
        set.add(One(0x1A), "AR", calculate::<A, Registers, u32, u32>(add));
        set.add(One(0x5A), "A", calculate::<A, Storage, u32, u32>(add));
        set.add(One(0x4A), "AH", calculate::<A, Storage, u32, i16>(add));
        set.add(One(0x1B), "SR", calculate::<A, Registers, u32, u32>(subtract));
        set.add(One(0x5B), "S", calculate::<A, Storage, u32, u32>(subtract));
        set.add(One(0x4B), "SH", calculate::<A, Storage, u32, i16>(subtract));
        set.add(One(0x1E), "ALR", calculate::<A, Registers, u32, u32>(add_logical));
        set.add(One(0x5E), "AL", calculate::<A, Storage, u32, u32>(add_logical));
        set.add(One(0x1F), "SLR", calculate::<A, Registers, u32, u32>(subtract_logical));
        set.add(One(0x5F), "SL", calculate::<A, Storage, u32, u32>(subtract_logical));
        set.add(One(0x4C), "MH", replace::<A, Storage, u32, i16>(super::handlers::multiply_single));

        // Bit operations.
        set.add(One(0x14), "NR", calculate::<A, Registers, u32, u32>(and));
        set.add(One(0x54), "N", calculate::<A, Storage, u32, u32>(and));
        set.add(One(0x16), "OR", calculate::<A, Registers, u32, u32>(or));
        set.add(One(0x56), "O", calculate::<A, Storage, u32, u32>(or));
        set.add(One(0x17), "XR", calculate::<A, Registers, u32, u32>(xor));
        set.add(One(0x57), "X", calculate::<A, Storage, u32, u32>(xor));

        // Comparisons.
        set.add(One(0x19), "CR", test::<A, Registers, u32, u32>(compare));
        set.add(One(0x59), "C", test::<A, Storage, u32, u32>(compare));
        set.add(One(0x49), "CH", test::<A, Storage, u32, i16>(compare));
        set.add(One(0x15), "CLR", test::<A, Registers, u32, u32>(compare_logical));
        set.add(One(0x55), "CL", test::<A, Storage, u32, u32>(compare_logical));

        // Shifts.
        set.add(One(0x88), "SRL", shift_logical(|value, count| value >> count));
        set.add(One(0x89), "SLL", shift_logical(|value, count| value << count));
        set.add(One(0x8A), "SRA", shift_right);
        set.add(One(0x8B), "SLA", shift_left);
        set.add(One(0x8C), "SRDL", shift_double_logical(|value, count| value >> count));
        set.add(One(0x8D), "SLDL", shift_double_logical(|value, count| value << count));

        // Bytes in storage.
        set.add(One(0x92), "MVI", move_immediate::<A, false>);
        set.add(One(0x95), "CLI", compare_immediate::<A, false>);
        set.add(One(0x91), "TM", test_under_mask::<A, false>);
        set.add(One(0x94), "NI", change_byte::<A, false>(|byte, mask| byte & mask));
        set.add(One(0x96), "OI", change_byte::<A, false>(|byte, mask| byte | mask));
        set.add(One(0x97), "XI", change_byte::<A, false>(|byte, mask| byte ^ mask));
        set.add(One(0xD2), "MVC", move_characters);
        set.add(One(0xD5), "CLC", compare_characters);
        set.add(One(0xD4), "NC", change_characters(|first, second| first & second));
        set.add(One(0xD6), "OC", change_characters(|first, second| first | second));
        set.add(One(0xD7), "XC", change_characters(|first, second| first ^ second));

        // Branches.
        set.add(One(0x07), "BCR", branch_on_condition_register);
        set.add(One(0x47), "BC", branch_on_condition);
        set.add(One(0x05), "BALR", branch_register::<A>(save_link_information));
        set.add(One(0x45), "BAL", branch_storage::<A>(save_link_information));
        set.add(One(0x0D), "BASR", branch_register::<A>(save_return_address));
        set.add(One(0x4D), "BAS", branch_storage::<A>(save_return_address));
        set.add(One(0x06), "BCTR", branch_on_count_register);
        set.add(One(0x46), "BCT", branch_on_count::<A, u32, false>);
        set.add(One(0x44), "EX", execute);

        // Program status.
        set.add(One(0x04), "SPM", set_program_mask);
        set.add(Two(0xB222), "IPM", insert_program_mask);
        set.add(One(0x0A), "SVC", |cpu: &mut Cpu<A>, op: I| cpu.supervisor_call(op.i));
        set.add(One(0x82), "LPSW", load_program_status_word);
    }
}

/// Returns the value of each byte that the mask selects, from left to right, as
/// the number of bits to its right.
///
/// - `mask`: four bits. The high bit selects the left byte of a word.
fn selected_shifts(mask: Register) -> impl Iterator<Item = u32> {
    (0..4).filter(move |byte| mask.number() & 8 >> byte != 0).map(|byte| 24 - 8 * byte)
}

/// `ICM`: loads bytes into the register bytes that the mask selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
fn insert_characters_under_mask<A: Arch>(cpu: &mut Cpu<A>, op: Shift) -> Result<(), Trap> {
    let mut bytes = [0; 4];
    let length = selected_shifts(op.r3).count();
    // If the mask is zero, the CPU examines access to one byte.
    cpu.fetch_bytes(cpu.address(op.a2), &mut bytes[..length.max(1)])?;
    bytes[length..].fill(0);

    let mut value: u32 = cpu.register(op.r1);
    for (shift, &byte) in selected_shifts(op.r3).zip(&bytes) {
        value = value & !(0xFF << shift) | u32::from(byte) << shift;
    }
    cpu.set_register(op.r1, value);
    cpu.psw.condition = sign_condition(u32::from_be_bytes(bytes));
    Ok(())
}

/// `STCM`: stores the register bytes that the mask selects.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r3` is the mask.
fn store_characters_under_mask<A: Arch>(cpu: &mut Cpu<A>, op: Shift) -> Result<(), Trap> {
    let value: u32 = cpu.register(op.r1);
    let mut bytes = [0; 4];
    let mut length = 0;
    for shift in selected_shifts(op.r3) {
        bytes[length] = (value >> shift) as u8;
        length += 1;
    }
    if length == 0 {
        return Ok(());
    }
    cpu.store_bytes(cpu.address(op.a2), &bytes[..length])
}

/// Returns the shift count: the low six bits of the operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn shift_count<A: Arch>(cpu: &Cpu<A>, op: Shift) -> u32 {
    cpu.address(op.a2) as u32 & 63
}

/// Makes a handler for `SRL` or `SLL`.
///
/// - `shift`: shifts a number. The number has 64 bits, because the count can be
///   larger than 31.
fn shift_logical<A: Arch>(
    shift: impl Fn(u64, u32) -> u64 + Copy + 'static,
) -> impl Handler<A, Shift> {
    move |cpu: &mut Cpu<A>, op: Shift| {
        let value: u32 = cpu.register(op.r1);
        cpu.set_register(op.r1, shift(value.into(), shift_count(cpu, op)) as u32);
        Ok(())
    }
}

/// Makes a handler for `SRDL` or `SLDL`.
///
/// - `shift`: shifts the number in a pair of registers.
fn shift_double_logical<A: Arch>(
    shift: impl Fn(u64, u32) -> u64 + Copy + 'static,
) -> impl Handler<A, Shift> {
    move |cpu: &mut Cpu<A>, op: Shift| {
        cpu.require_alignment(op.r1.number().into(), 2)?;
        let (high, low): (u32, u32) = (cpu.register(op.r1), cpu.register(op.r1.next()));
        let value = shift(u64::from(high) << 32 | u64::from(low), shift_count(cpu, op));
        cpu.set_register(op.r1, (value >> 32) as u32);
        cpu.set_register(op.r1.next(), value as u32);
        Ok(())
    }
}

/// `SRA`: shifts a signed number to the right.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn shift_right<A: Arch>(cpu: &mut Cpu<A>, op: Shift) -> Result<(), Trap> {
    let value = cpu.register::<i32>(op.r1) >> shift_count(cpu, op).min(31);
    cpu.set_register(op.r1, value as u32);
    cpu.psw.condition = sign_condition(value as u32);
    Ok(())
}

/// `SLA`: shifts a signed number to the left. The sign does not change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn shift_left<A: Arch>(cpu: &mut Cpu<A>, op: Shift) -> Result<(), Trap> {
    // The count is less than 64, and the number has 32 bits. Thus 128 bits hold
    // the exact result.
    let value = cpu.register::<i32>(op.r1);
    let exact = i128::from(value) << shift_count(cpu, op);
    let result = exact as u32 & 0x7FFF_FFFF | value as u32 & 0x8000_0000;
    let outcome = signed(result, i32::try_from(exact).is_err());
    cpu.set_register(op.r1, outcome.value);
    cpu.psw.condition = outcome.condition;
    if outcome.overflow && cpu.psw.program_mask & Psw::FIXED_POINT_OVERFLOW != 0 {
        return Err(ProgramCode::FIXED_POINT_OVERFLOW.into());
    }
    Ok(())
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

/// Makes a handler for `NC`, `OC` or `XC`. It changes one byte at a time, from
/// left to right.
///
/// - `change`: calculates a byte of the first operand from the two bytes.
fn change_characters<A: Arch>(
    change: impl Fn(u8, u8) -> u8 + Copy + 'static,
) -> impl Handler<A, Ss> {
    move |cpu: &mut Cpu<A>, op: Ss| {
        let second = cpu.span(cpu.address(op.a2), op.length, Access::Fetch)?;
        let first = cpu.span(cpu.address(op.a1), op.length, Access::Store)?;
        let mut all = 0;
        for offset in 0..op.length {
            let storage = cpu.storage();
            let byte = change(storage.load(first.at(offset))?, storage.load(second.at(offset))?);
            storage.store(first.at(offset), byte)?;
            all |= byte;
        }
        cpu.psw.condition = u8::from(all != 0);
        Ok(())
    }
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

/// Returns the branch address in a register, or `None` for register 0.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
fn branch_address<A: Arch>(cpu: &Cpu<A>, register: Register) -> Option<u64> {
    (register.index() != 0).then(|| cpu.register(register))
}

/// `BCR`: branches if the mask selects the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the mask.
fn branch_on_condition_register<A: Arch>(cpu: &mut Cpu<A>, op: Registers) -> Result<(), Trap> {
    if let Some(target) = branch_address(cpu, op.r2).filter(|_| is_selected(cpu, op.r1)) {
        cpu.branch(target);
    }
    // `BCR 15,0` and `BCR 14,0` make all earlier stores visible to other CPUs.
    if op.r2.index() == 0 && op.r1.number() >= 14 {
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

/// `BC`: branches if the mask selects the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the mask.
fn branch_on_condition<A: Arch>(cpu: &mut Cpu<A>, op: Storage) -> Result<(), Trap> {
    if is_selected(cpu, op.r1) {
        cpu.branch(cpu.address(op.a2));
    }
    Ok(())
}

/// Writes the link information of `BAL` and `BALR` to a register. In the 24-bit
/// address mode, this includes the instruction length, the condition code and
/// the program mask.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
fn save_link_information<A: Arch>(cpu: &mut Cpu<A>, register: Register) {
    if cpu.psw.mode() == AddressMode::Bits24 {
        let high = cpu.length >> 1 << 6 | program_mask_bits(cpu);
        cpu.set_register(register, u32::from(high) << 24 | cpu.psw.address as u32);
    } else {
        save_return_address(cpu, register);
    }
}

/// Makes a handler for `BALR` or `BASR`.
///
/// - `save`: writes the return address to a register.
fn branch_register<A: Arch>(
    save: impl Fn(&mut Cpu<A>, Register) + Copy + 'static,
) -> impl Handler<A, Registers> {
    move |cpu: &mut Cpu<A>, op: Registers| {
        // The two operands can be the same register. Thus read it first.
        let target = branch_address(cpu, op.r2);
        save(cpu, op.r1);
        if let Some(target) = target {
            cpu.branch(target);
        }
        Ok(())
    }
}

/// Makes a handler for `BAL` or `BAS`.
///
/// - `save`: writes the return address to a register.
fn branch_storage<A: Arch>(
    save: impl Fn(&mut Cpu<A>, Register) + Copy + 'static,
) -> impl Handler<A, Storage> {
    move |cpu: &mut Cpu<A>, op: Storage| {
        let target = cpu.address(op.a2);
        save(cpu, op.r1);
        cpu.branch(target);
        Ok(())
    }
}

/// `BCTR`: subtracts one from a register, and branches if the result is not
/// zero. If the second operand is register 0, it does not branch.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn branch_on_count_register<A: Arch>(cpu: &mut Cpu<A>, op: Registers) -> Result<(), Trap> {
    let target = branch_address(cpu, op.r2);
    if let (true, Some(target)) = (count_down::<A, u32>(cpu, op.r1), target) {
        cpu.branch(target);
    }
    Ok(())
}

/// `EX`: executes the instruction at the operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low byte of `r1` changes the target instruction.
fn execute<A: Arch>(cpu: &mut Cpu<A>, op: Storage) -> Result<(), Trap> {
    let modifier = if op.r1.index() == 0 { 0 } else { cpu.register(op.r1) };
    cpu.execute_at(cpu.address(op.a2), modifier)
}

/// Returns the condition code and the program mask as one byte.
///
/// - `cpu`: the CPU that executes the instruction.
fn program_mask_bits<A: Arch>(cpu: &Cpu<A>) -> u8 {
    cpu.psw.condition << 4 | cpu.psw.program_mask
}

/// `SPM`: loads the condition code and the program mask from a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn set_program_mask<A: Arch>(cpu: &mut Cpu<A>, op: Registers) -> Result<(), Trap> {
    let bits = (cpu.register::<u32>(op.r1) >> 24) as u8;
    cpu.psw.condition = bits >> 4 & 3;
    cpu.psw.program_mask = bits & 15;
    Ok(())
}

/// `IPM`: inserts the condition code and the program mask into a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn insert_program_mask<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let low = cpu.register::<u32>(op.r1) & 0x00FF_FFFF;
    cpu.set_register(op.r1, u32::from(program_mask_bits(cpu)) << 24 | low);
    Ok(())
}

/// `LPSW`: replaces the PSW.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn load_program_status_word<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let address = cpu.address(op.a2);
    cpu.require_alignment(address, 8)?;
    let mut bytes = [0; 8];
    cpu.fetch_bytes(address, &mut bytes)?;
    cpu.load_psw(A::decode_short_psw(&bytes))
}
