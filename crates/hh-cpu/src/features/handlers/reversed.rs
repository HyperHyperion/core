// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that load and store numbers with the low byte first.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Rxy, SecondOperand};
use crate::operand::Operand;
use crate::program::Trap;

/// Returns an operand with its bytes in the opposite order.
///
/// - `value`: the operand.
#[inline(always)]
fn reverse<M: Operand>(value: M) -> u64 {
    value.to_bits().swap_bytes() >> (64 - 8 * M::SIZE)
}

/// `LRV`, `LRVH`, `LRVG` and others: loads an operand, and reverses its bytes. The
/// other bits of the register do not change.
///
/// - `F`: the instruction format.
/// - `M`: the type of the operand.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_reversed<A: Arch, F: SecondOperand, M: Operand>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let value = reverse::<M>(op.second(cpu)?);
    let others = !(u64::MAX >> (64 - 8 * M::SIZE));
    cpu.set_register(op.first(), cpu.register::<u64>(op.first()) & others | value);
    Ok(())
}

/// `STRV`, `STRVH`, `STRVG`: stores the low part of a register with its bytes in the
/// opposite order.
///
/// - `M`: the type that the instruction stores.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_reversed<A: Arch, M: Operand>(cpu: &mut Cpu<A>, op: Rxy) -> Result<(), Trap> {
    let value = reverse(cpu.register::<M>(op.r1));
    cpu.store(cpu.operand(op.a2), M::from_bits(value))
}
