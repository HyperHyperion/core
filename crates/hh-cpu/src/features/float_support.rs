// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Floating-point instructions that do not depend on the number format.

use super::handlers::load_float;
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::float::{FloatSize, read_checked};
use crate::format::{Rre, RrfA};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::Trap;

/// The sign bit of a floating-point register.
const SIGN: u64 = 1 << 63;

/// The instructions that load an extended number or a zero.
#[derive(Clone, Copy, Debug)]
pub struct FloatSupport;

impl<A: Arch> Feature<A> for FloatSupport {
    fn name(&self) -> &'static str {
        "float-support"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB365), "LXR", load_float::<A, Rre, u128>);
        set.add(Two(0xB374), "LZER", load_zero::<A, u32>);
        set.add(Two(0xB375), "LZDR", load_zero::<A, u64>);
        set.add(Two(0xB376), "LZXR", load_zero::<A, u128>);
    }
}

/// The floating-point-support-sign-handling facility. The instructions change only the sign
/// bit, and do not set the condition code.
#[derive(Clone, Copy, Debug)]
pub struct FloatSignHandling;

impl<A: Arch> Feature<A> for FloatSignHandling {
    fn name(&self) -> &'static str {
        "float-sign-handling"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB370), "LPDFR", |cpu, op| change_bits(cpu, op, |bits| bits & !SIGN));
        set.add(Two(0xB371), "LNDFR", |cpu, op| change_bits(cpu, op, |bits| bits | SIGN));
        set.add(Two(0xB373), "LCDFR", |cpu, op| change_bits(cpu, op, |bits| bits ^ SIGN));
        set.add(Two(0xB372), "CPSDR", copy_sign);
    }
}

/// The FPR-GR-transfer facility.
#[derive(Clone, Copy, Debug)]
pub struct FloatRegisterTransfer;

impl Feature<ZArch> for FloatRegisterTransfer {
    fn name(&self) -> &'static str {
        "float-register-transfer"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB3C1), "LDGR", load_from_general);
        set.add(Two(0xB3CD), "LGDR", load_into_general);
    }
}

/// `LZER`, `LZDR`, `LZXR`: loads zero.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The instruction does not use `r2`.
fn load_zero<A: Arch, S: FloatSize + Default>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    S::require(cpu, op.r1)?;
    S::default().write(cpu, op.r1);
    Ok(())
}

/// `LPDFR`, `LNDFR`, `LCDFR`: copies a register, and changes the sign.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `change`: calculates the bits of the result.
fn change_bits<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Rre,
    change: impl Fn(u64) -> u64,
) -> Result<(), Trap> {
    u64::require(cpu, op.r1)?;
    let bits = read_checked(cpu, op.r2)?;
    cpu.set_float_register(op.r1, change(bits));
    Ok(())
}

/// `CPSDR`: copies the second operand, with the sign of the third operand.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn copy_sign<A: Arch>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    u64::require(cpu, op.r1)?;
    let number: u64 = read_checked(cpu, op.r2)?;
    let sign: u64 = read_checked(cpu, op.r3)?;
    cpu.set_float_register(op.r1, number & !SIGN | sign & SIGN);
    Ok(())
}

/// `LDGR`: copies a general register to a floating-point register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the general register.
fn load_from_general(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    u64::require(cpu, op.r1)?;
    cpu.set_float_register(op.r1, cpu.register(op.r2));
    Ok(())
}

/// `LGDR`: copies a floating-point register to a general register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` is the general register.
fn load_into_general(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    let number: u64 = read_checked(cpu, op.r2)?;
    cpu.set_register(op.r1, number);
    Ok(())
}
