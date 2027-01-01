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

//! Compare-and-swap-and-store facilities: the `CSST` instruction.

use crate::access::Access;
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Ssf};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Nibble;
use crate::operand::Word;
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// The name of [`CompareSwapStore`].
const NAME: &str = "compare-and-swap-and-store";
/// The facility that adds operands of 16 bytes.
const FACILITY_2: u16 = 33;

/// The compare-and-swap-and-store facility.
#[derive(Clone, Copy, Debug)]
pub struct CompareSwapStore;

impl Feature<ZArch> for CompareSwapStore {
    fn name(&self) -> &'static str {
        NAME
    }

    fn facilities(&self) -> &'static [u16] {
        &[32]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Nibble(0xC8, 0x2), "CSST", compare_and_swap_and_store);
    }
}

/// Compare-and-swap-and-store facility 2. It adds operands of 16 bytes to `CSST`, which
/// examines the facility bit.
#[derive(Clone, Copy, Debug)]
pub struct CompareSwapStore2;

impl<A: Arch> Feature<A> for CompareSwapStore2 {
    fn name(&self) -> &'static str {
        "compare-and-swap-and-store-2"
    }

    fn facilities(&self) -> &'static [u16] {
        &[FACILITY_2]
    }

    fn requires(&self) -> &'static [&'static str] {
        &[NAME]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// `CSST`: replaces the first operand if it is equal to the third operand, and then
/// stores a value at the second operand. Otherwise, the instruction loads the first
/// operand into the third operand.
///
/// - Register 0 contains the function code, which selects the size of the first
///   operand, and the store characteristic, which selects the size of the second.
/// - Register 1 contains the address of the parameter list: the replacement value, and
///   the value to store at offset 16.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn compare_and_swap_and_store(cpu: &mut Cpu<ZArch>, op: Ssf) -> Result<(), Trap> {
    let control: u32 = cpu.register(Register::new(0));
    let [_, _, characteristic, function] = control.to_be_bytes();
    let maximum = if cpu.instructions().has_facility(FACILITY_2) { (2, 4) } else { (1, 3) };
    if function > maximum.0 || characteristic > maximum.1 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let (swap_size, store_size) = (4 << function, 1 << characteristic);
    let (first, second) = (cpu.operand(op.a1), cpu.operand(op.a2));
    cpu.require_alignment(first.address, swap_size)?;
    cpu.require_alignment(second.address, store_size)?;
    if swap_size == 16 {
        cpu.require_even(op.r3)?;
    }

    // Find each exception before the change to storage.
    let mut list = cpu.register_operand(Register::new(1));
    list.address &= !15;
    let second = cpu.span(second, store_size, Access::Store)?;
    let mut value = [0; 16];
    let value = &mut value[..store_size as usize];
    cpu.fetch_bytes(cpu.after(list, 16), value)?;

    let is_equal = match swap_size {
        4 => swap::<u32>(cpu, first, op.r3, list)?,
        8 => swap::<u64>(cpu, first, op.r3, list)?,
        _ => swap_quadword(cpu, first, op.r3, list)?,
    };
    cpu.psw.condition = u8::from(!is_equal);
    if is_equal { cpu.write_span(second, value) } else { Ok(()) }
}

/// Replaces an integer in storage if it is equal to a register. Otherwise, it loads the
/// register. It returns true if the integer was equal.
///
/// - `W`: the type of the integer.
/// - `cpu`: the CPU that executes the instruction.
/// - `at`: the place of the integer.
/// - `register`: the register.
/// - `list`: the place of the new value.
fn swap<W: Word>(
    cpu: &mut Cpu<ZArch>,
    at: Location,
    register: Register,
    list: Location,
) -> Result<bool, Trap> {
    let (expected, new) = (cpu.register::<W>(register), cpu.fetch(list)?);
    let old = cpu.compare_and_swap(at, expected, new)?;
    if old != expected {
        cpu.set_register(register, old);
    }
    Ok(old == expected)
}

/// Does the function of [`swap`] with 16 bytes in two registers.
///
/// - `cpu`, `at`, `register`, `list`: see [`swap`].
fn swap_quadword(
    cpu: &mut Cpu<ZArch>,
    at: Location,
    register: Register,
    list: Location,
) -> Result<bool, Trap> {
    let expected = cpu.quadword_register(register);
    let new = cpu.quadword(list, Access::Fetch)?;
    let new = cpu.storage().load(new)?;
    let absolute = cpu.quadword(at, Access::Store)?;
    let old = cpu.storage().compare_and_swap(absolute, expected, new)?;
    if old != expected {
        cpu.set_quadword_register(register, old);
    }
    Ok(old == expected)
}
