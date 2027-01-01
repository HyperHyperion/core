// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that read and change the floating-point-control register (FPC).

use super::FLOAT_EXTENSION;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::FloatControl;
use crate::format::{Rre, S};
use crate::program::{ProgramCode, Trap};

/// `SRNM`: sets the two right bits of the binary rounding mode.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The address contains the bits.
pub fn set_rounding_mode<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    // Without the floating-point-extension facility, the third bit is always zero.
    let mode = cpu.address(op.a2) as u32 & 3;
    cpu.float_control = cpu.float_control.with_binary_rounding(mode)?;
    Ok(())
}

/// `SRNMB`: sets the binary rounding mode.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The address contains the mode.
pub fn set_wide_rounding_mode<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    let mode = cpu.address(op.a2) as u32 & 0xFF;
    if mode > FloatControl::BINARY_ROUNDING {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    cpu.float_control = cpu.float_control.with_binary_rounding(mode)?;
    Ok(())
}

/// `STFPC`: stores the register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn store<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    cpu.store(cpu.operand(op.a2), cpu.float_control.0)
}

/// `LFPC`: loads the register from storage.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    let value = cpu.fetch(cpu.operand(op.a2))?;
    set(cpu, value)
}

/// `SFPC`: loads the register from a general register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The instruction does not use `r2`.
pub fn load_from_general<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    set(cpu, cpu.register(op.r1))
}

/// `EFPC`: copies the register to a general register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The instruction does not use `r2`.
pub fn extract<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    cpu.set_register(op.r1, cpu.float_control.0);
    Ok(())
}

/// Changes the register, if all bits of the new value are permitted.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `value`: the new value.
fn set<A: Arch>(cpu: &mut Cpu<A>, value: u32) -> Result<(), Trap> {
    let has_extension = cpu.instructions().has_facility(FLOAT_EXTENSION);
    cpu.float_control = FloatControl::new(value, has_extension)?;
    Ok(())
}
