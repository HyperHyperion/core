// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c and esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that put registers into the trace table: `TRACE` and `TRACG`.
//!
//! The entries that the CPU makes for branches and for other events are not part of these
//! features. See the functions of [`Cpu`] whose names start with `trace`.

use super::handlers::registers;
use crate::arch::{Arch, Cr0, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Rs;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Six};
use crate::operand::Word;
use crate::program::Trap;
use crate::tracing::TraceEntry;

/// The facility for the instruction `STCKF`.
const STORE_CLOCK_FAST: u16 = 25;

/// The instruction `TRACE`.
#[derive(Clone, Copy, Debug)]
pub struct Tracing;

impl<A: Arch> Feature<A> for Tracing {
    fn name(&self) -> &'static str {
        "tracing"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0x99), "TRACE", trace::<A, u32, false>);
    }
}

/// The instruction `TRACG`.
#[derive(Clone, Copy, Debug)]
pub struct TracingLong;

impl Feature<ZArch> for TracingLong {
    fn name(&self) -> &'static str {
        "tracing-long"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["tracing"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xEB, 0x0F), "TRACG", trace::<ZArch, u64, true>);
    }
}

/// `TRACE`, `TRACG`: puts the clock, an operand and registers into the trace table. The
/// instruction has no effect if the control program or the operand does not request it.
///
/// - `W`: the part of each register that the entry contains.
/// - `LONG`: true if the instruction has a displacement of 20 bits.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Bit 0 of the storage operand prevents the entry.
fn trace<A: Arch, W: Word, const LONG: bool>(cpu: &mut Cpu<A>, op: Rs<LONG>) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 4)?;
    if !cpu.is_tracing(A::TRACING.explicit) {
        return Ok(());
    }
    let mut operand: u32 = cpu.fetch(at)?;
    if operand & 0x8000_0000 != 0 {
        return Ok(());
    }

    let is_fast = cpu.control[0] & Cr0::FAST_TRACE_CLOCK != 0
        && cpu.instructions().has_facility(STORE_CLOCK_FAST);
    let clock = if is_fast && W::BITS == 32 { cpu.clock().now() } else { cpu.clock().unique() };
    if is_fast {
        // Each machine puts a different value here. This one is zero.
        operand &= 0xFF00_FFFF;
    }
    let contents = registers(op.r1, op.r3).map(|register| cpu.register::<u64>(register));
    let entry = TraceEntry::explicit(W::BITS == 64, clock, operand, contents);
    cpu.trace(entry)
}
