// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that copy floating-point numbers. They do not depend on the number format.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::{FloatOperands, FloatSize};
use crate::format::Rx;
use crate::operand::Operand;
use crate::program::Trap;

/// `LER`, `LE`, `LDR`, `LD`, `LXR` and others: loads a number.
///
/// - `F`: the format of the instruction.
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_float<A: Arch, F: FloatOperands, S: FloatSize>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    S::require(cpu, op.first())?;
    let number: S = op.second(cpu)?;
    number.write(cpu, op.first());
    Ok(())
}

/// `STE`, `STD`, `STEY`, `STDY`: stores a number.
///
/// - `S`: the size of the number.
/// - `LONG`: true if the displacement has 20 bits.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store_float<A: Arch, S: FloatSize + Operand, const LONG: bool>(
    cpu: &mut Cpu<A>,
    op: Rx<LONG>,
) -> Result<(), Trap> {
    S::require(cpu, op.r1)?;
    cpu.store(cpu.operand(op.a2), S::read(cpu, op.r1))
}
