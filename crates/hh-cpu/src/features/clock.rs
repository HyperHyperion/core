// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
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
use crate::format::{E, Register, S, Ssf};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, Two};
use crate::program::{ProgramCode, Trap};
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
        set.add(Two(0x0107), "SCKPF", set_programmable_field);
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

/// The extract-CPU-time facility: the `ECTG` instruction.
#[derive(Clone, Copy, Debug)]
pub struct ExtractCpuTime;

impl Feature<ZArch> for ExtractCpuTime {
    fn name(&self) -> &'static str {
        "extract-cpu-time"
    }

    fn facilities(&self) -> &'static [u16] {
        &[31]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Nibble(0xC8, 0x1), "ECTG", extract_cpu_time);
    }
}

/// `ECTG`: calculates the CPU time since the control program stored a value of the CPU
/// timer.
///
/// - `cpu`: the CPU that executes the instruction. Register 0 receives the first operand
///   minus the CPU timer, and register 1 receives the second operand.
/// - `op`: the operands. `r3` contains an address, and receives the doubleword there.
fn extract_cpu_time(cpu: &mut Cpu<ZArch>, op: Ssf) -> Result<(), Trap> {
    if cpu.yield_to_timer() {
        return Ok(());
    }
    let start: u64 = cpu.fetch(cpu.operand(op.a1))?;
    let second: u64 = cpu.fetch(cpu.operand(op.a2))?;
    let third: u64 = cpu.fetch(cpu.register_operand(op.r3))?;
    let time = start.wrapping_sub(cpu.cpu_timer() as u64);
    cpu.set_register(Register::new(0), time);
    cpu.set_register(Register::new(1), second);
    cpu.set_register(op.r3, third);
    Ok(())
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

/// `SCKPF`: changes the TOD programmable field of this CPU.
///
/// - `cpu`: the CPU that executes the instruction. Register 0 contains the field.
/// - `_op`: no operands.
fn set_programmable_field<A: Arch>(cpu: &mut Cpu<A>, _op: E) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let value: u32 = cpu.register(Register::new(0));
    cpu.programmable_field = value.try_into().map_err(|_| ProgramCode::SPECIFICATION)?;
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
    let clock = u128::from(cpu.clock().unique()) << 56 | u128::from(cpu.programmable_field);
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
