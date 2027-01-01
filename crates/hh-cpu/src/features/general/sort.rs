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

//! Instructions that sort and merge records: `CFC` and `UPT`.
//!
//! A sort program makes a codeword from two records with `CFC`. The record with the
//! higher codeword comes first in the sequence. `UPT` then moves the codewords through
//! a binary tree, and finds the next record of the sequence.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{E, Register, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::operand::Word;
use crate::program::Trap;
use crate::search::first_difference;
use crate::space::Space;

/// Adds the instructions of this module.
///
/// - `set`: the installer.
pub(super) fn install<A: Arch>(set: &mut Installer<A>) {
    set.add(Two(0x0102), "UPT", update_tree);
    set.add(Two(0xB21A), "CFC", compare_and_form_codeword);
}

/// `UPT`: moves the highest codeword to the front of a tree. The 64-bit address mode
/// uses codewords of 64 bits.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: no operands. The instruction always uses registers 0 to 5.
fn update_tree<A: Arch>(cpu: &mut Cpu<A>, _op: E) -> Result<(), Trap> {
    if cpu.psw.mode().is_64_bit() { update::<A, u64>(cpu) } else { update::<A, u32>(cpu) }
}

/// Does the function of `UPT`.
///
/// - Registers 0 and 1 contain the highest node: the codeword and its parameter.
/// - Registers 2 and 3 receive a node with an equal codeword.
/// - Register 4 contains the address of the tree, and register 5 the offset of the
///   last node.
///
/// - `W`: the type of a codeword and of its parameter.
/// - `cpu`: the CPU that executes the instruction.
fn update<A: Arch, W: Word>(cpu: &mut Cpu<A>) -> Result<(), Trap> {
    let [code, parameter, equal_code, equal_parameter, tree, offset] =
        [0, 1, 2, 3, 4, 5].map(Register::new);
    let node_size = 2 * W::SIZE;
    let tree_space = Space::from(tree);
    let tree = cpu.register::<W>(tree).to_bits();
    let mut current = cpu.register::<W>(offset).to_bits();
    cpu.require_alignment(tree | current, node_size)?;
    cpu.psw.condition = loop {
        // The parent of a node is at half of its offset.
        let parent = (current / 2) & !(node_size - 1);
        let highest = cpu.register::<W>(code);
        if parent == 0 || highest >= W::SIGN {
            cpu.set_register(offset, W::from_bits(parent));
            break if parent == 0 { 1 } else { 3 };
        }
        let first = tree_space.at(cpu.wrap(tree.wrapping_add(parent)));
        let second = cpu.after(first, W::SIZE);
        let (node_code, node_parameter) = (cpu.fetch::<W>(first)?, cpu.fetch::<W>(second)?);
        if node_code > highest {
            // Exchange the node and the registers. The node is in one block of storage.
            // Thus only the first store can cause an exception.
            cpu.store(first, highest)?;
            cpu.store(second, cpu.register::<W>(parameter))?;
            cpu.set_register(code, node_code);
            cpu.set_register(parameter, node_parameter);
        }
        // An exception before this point does not change the registers.
        cpu.set_register(offset, W::from_bits(parent));
        if node_code == highest {
            cpu.set_register(equal_code, node_code);
            cpu.set_register(equal_parameter, node_parameter);
            break 0;
        }
        current = parent;
    };
    Ok(())
}

/// `CFC`: compares two records, and makes a codeword for `UPT`. The 64-bit address
/// mode uses codewords with six bytes of data, and the other modes two bytes.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn compare_and_form_codeword<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    if cpu.psw.mode().is_64_bit() {
        form_codeword::<A, u64, 6>(cpu, op)
    } else {
        form_codeword::<A, u32, 2>(cpu, op)
    }
}

/// Does the function of `CFC`.
///
/// - Registers 1 and 3 contain the addresses of the records. If the records are out of
///   sequence, the registers change places.
/// - Register 2 contains the offset of the first data to compare. It receives the
///   codeword: the offset after the first difference, and the data that is different.
///
/// - `W`: the type of a codeword.
/// - `UNIT`: the number of bytes of data in a codeword.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand. The address contains the last offset, and its lowest bit
///   selects the descending sequence.
fn form_codeword<A: Arch, W: Word, const UNIT: usize>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    /// The maximum number of bytes in one part: a multiple of both unit sizes.
    const PART: usize = 252;
    let [first, codeword, third] = [1, 2, 3].map(Register::new);
    // Access register 1 is for both records.
    let space = Space::from(first);
    let first_address = cpu.register::<W>(first);
    let third_address = cpu.register::<W>(third);
    let mut state = cpu.register::<W>(codeword).to_bits();
    cpu.require_alignment(first_address.to_bits() | state | third_address.to_bits(), 2)?;
    let limit = cpu.address(op.a2);
    let (last, is_descending) = (limit & 0x7FFE, limit & 1 == 1);

    let (mut a, mut b) = ([0; PART], [0; PART]);
    loop {
        let offset = state & 0xFFFF;
        if offset > last {
            cpu.set_register(codeword, third_address.or(W::SIGN));
            cpu.psw.condition = 0;
            return Ok(());
        }
        let address = |record: W| cpu.wrap(record.to_bits().wrapping_add(offset));
        let (a_address, b_address) = (address(first_address), address(third_address));
        // Do not read from the next block of storage before it is necessary.
        let available = cpu.block_remainder(a_address).min(cpu.block_remainder(b_address));
        let units = (available as usize / UNIT)
            .clamp(1, PART / UNIT)
            .min((last - offset) as usize / UNIT + 1);
        let (a, b) = (&mut a[..units * UNIT], &mut b[..units * UNIT]);
        cpu.fetch_bytes(space.at(a_address), a)?;
        cpu.fetch_bytes(space.at(b_address), b)?;

        let Some(index) = first_difference(a, b) else {
            state += a.len() as u64;
            cpu.set_register(codeword, W::from_bits(state));
            continue;
        };
        let unit = index / UNIT * UNIT;
        let is_in_sequence = (a[index] < b[index]) != is_descending;
        // The codeword contains the data of the record that comes later. In the
        // ascending sequence, the codeword contains the complement.
        let data = if is_in_sequence { b } else { a };
        let bytes = &data[unit..unit + UNIT];
        let data = bytes
            .iter()
            .fold(0, |data, &byte| data << 8 | u64::from(if is_descending { byte } else { !byte }));
        let end = state + (unit + UNIT) as u64;
        cpu.set_register(codeword, W::from_bits(end << (8 * UNIT) | data));
        if !is_in_sequence {
            cpu.set_register(first, third_address);
            cpu.set_register(third, first_address);
        }
        cpu.psw.condition = if is_in_sequence { 1 } else { 2 };
        return Ok(());
    }
}
