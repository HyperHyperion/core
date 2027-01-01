// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esame.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The facilities that save or set information about the current program: the
//! breaking-event-address register and the program parameter.

use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Address, S, Siy};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use crate::program::Trap;
use crate::space::Location;

/// The BEAR-enhancement facility. A control program can use it to keep the
/// breaking-event address of an interrupted program.
#[derive(Clone, Copy, Debug)]
pub struct BreakingEventAddress;

impl Feature<ZArch> for BreakingEventAddress {
    fn name(&self) -> &'static str {
        "bear-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[193]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB200), "LBEAR", |cpu: &mut Cpu<ZArch>, op: S| {
            cpu.breaking_event = cpu.fetch(privileged_doubleword(cpu, op.a2)?)?;
            Ok(())
        });
        set.add(Two(0xB201), "STBEAR", |cpu: &mut Cpu<ZArch>, op: S| {
            cpu.store(privileged_doubleword(cpu, op.a2)?, cpu.breaking_event)
        });
        set.add(Six(0xEB, 0x71), "LPSWEY", |cpu: &mut Cpu<ZArch>, op: Siy| {
            // The difference from `LPSWE` is that this is not a breaking event.
            let mut bytes = [0; 16];
            cpu.fetch_bytes(privileged_doubleword(cpu, op.a1)?, &mut bytes)?;
            cpu.replace_psw(ZArch::decode_psw(&bytes))
        });
    }
}

/// The load-program-parameter facility: the `LPP` instruction.
#[derive(Clone, Copy, Debug)]
pub struct ProgramParameter;

impl Feature<ZArch> for ProgramParameter {
    fn name(&self) -> &'static str {
        "program-parameter"
    }

    fn facilities(&self) -> &'static [u16] {
        &[40]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB280), "LPP", |cpu: &mut Cpu<ZArch>, op: S| {
            // Only the CPU-measurement facilities use the parameter, and this CPU does not
            // have them. Thus the instruction only examines its operand.
            cpu.fetch::<u64>(privileged_doubleword(cpu, op.a2)?).map(drop)
        });
    }
}

/// Returns the operand of a privileged instruction. Its address must be a multiple of eight.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `operand`: the operand.
fn privileged_doubleword(cpu: &Cpu<ZArch>, operand: Address) -> Result<Location, Trap> {
    cpu.require_supervisor()?;
    let at = cpu.operand(operand);
    cpu.require_alignment(at.address, 8)?;
    Ok(at)
}
