// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Translated to Rust from control.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions for the time-of-day clock and the timers.

use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::S;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::Trap;
use crate::space::Location;

/// The low bits of the clock comparator that the CPU ignores.
const IGNORED_BITS: u64 = 0xFF;

/// The time-of-day clock, the clock comparator and the CPU timer.
#[derive(Clone, Copy, Debug)]
pub struct Timing;

impl<A: Arch> Feature<A> for Timing {
    fn name(&self) -> &'static str {
        "timing"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB204), "SCK", set_clock);
        set.add(Two(0xB205), "STCK", store_clock);
        set.add(Two(0xB206), "SCKC", set_clock_comparator);
        set.add(Two(0xB207), "STCKC", store_clock_comparator);
        set.add(Two(0xB208), "SPT", set_cpu_timer);
        set.add(Two(0xB209), "STPT", store_cpu_timer);
    }
}

/// The extended format of the time-of-day clock.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedClock;

impl<A: Arch> Feature<A> for ExtendedClock {
    fn name(&self) -> &'static str {
        "extended-clock"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB278), "STCKE", store_clock_extended);
    }
}

/// A fast version of `STCK`.
#[derive(Clone, Copy, Debug)]
pub struct StoreClockFast;

impl Feature<ZArch> for StoreClockFast {
    fn name(&self) -> &'static str {
        "store-clock-fast"
    }

    fn facilities(&self) -> &'static [u16] {
        &[25]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB27C), "STCKF", |cpu: &mut Cpu<ZArch>, op: S| {
            // Two values can be equal. Thus the CPUs do not exchange data.
            cpu.store(cpu.operand(op.a2), cpu.clock().now())?;
            cpu.psw.condition = 0;
            Ok(())
        });
    }
}

/// Returns the operand of a privileged clock instruction. Its address must
/// be a multiple of eight.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn privileged_operand<A: Arch>(cpu: &Cpu<A>, op: S) -> Result<Location, Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 8)?;
    Ok(at)
}

/// `SCK`: changes the time-of-day clock.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_clock<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let value = cpu.fetch(privileged_operand(cpu, op)?)?;
    cpu.clock().set(value);
    cpu.examine_timers();
    cpu.psw.condition = 0;
    Ok(())
}

/// `STCK`: stores the time-of-day clock.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_clock<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.store(cpu.operand(op.a2), cpu.clock().unique())?;
    cpu.psw.condition = 0;
    Ok(())
}

/// `STCKE`: stores the time-of-day clock in 16 bytes: the epoch index, the 64-bit
/// clock, zeros, and the TOD programmable field.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_clock_extended<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    // Keep the exact value of `unique`, because its low bits make it different
    // from all other values.
    let clock = u128::from(cpu.clock().unique()) << 56;
    cpu.store_bytes(cpu.operand(op.a2), &clock.to_be_bytes())?;
    cpu.psw.condition = 0;
    Ok(())
}

/// `SCKC`: changes the clock comparator.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_clock_comparator<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let value: u64 = cpu.fetch(privileged_operand(cpu, op)?)?;
    cpu.set_clock_comparator(value & !IGNORED_BITS);
    Ok(())
}

/// Stores a timer. If the timer must cause an interruption, the interruption
/// occurs first.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
/// - `read`: returns the timer.
fn store_timer<A: Arch>(
    cpu: &mut Cpu<A>,
    op: S,
    read: impl Fn(&Cpu<A>) -> u64,
) -> Result<(), Trap> {
    let at = privileged_operand(cpu, op)?;
    if cpu.yield_to_timer() {
        return Ok(());
    }
    cpu.store(at, read(cpu))
}

/// `STCKC`: stores the clock comparator.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_clock_comparator<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    store_timer(cpu, op, Cpu::clock_comparator)
}

/// `SPT`: changes the CPU timer.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn set_cpu_timer<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    let value = cpu.fetch(privileged_operand(cpu, op)?)?;
    cpu.set_cpu_timer(value);
    Ok(())
}

/// `STPT`: stores the CPU timer.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn store_cpu_timer<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    store_timer(cpu, op, |cpu| cpu.cpu_timer() as u64)
}
