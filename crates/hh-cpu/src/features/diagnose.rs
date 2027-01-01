// SPDX-License-Identifier: QPL-1.0
// DIAGNOSE.C   (C) Copyright Roger Bowler, 2000-2012
// VM.C         (C) Copyright Roger Bowler, 2000-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Additional credits:
//      Hercules-specific diagnose calls by Jay Maynard.
//      Set/reset bad frame indicator call by Jan Jaeger.
// Translated to Rust from diagnose.c and vm.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `DIAGNOSE`, which gives a program access to functions of the machine and not of the
//! architecture.
//!
//! This version contains only the function for commands of the operator. Each different
//! function causes a specification exception.

use hh_processor::{Exit, code_page};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rs};
use crate::instruction_set::{Installer, Opcode};
use crate::program::{ProgramCode, Trap};
use crate::space::Space;

/// The function that does a command of the operator.
const COMMAND: u32 = 0x008;
/// The maximum number of characters in a command.
const COMMAND_LIMIT: usize = 256;
/// The maximum number of bytes in one access to storage.
const STORE_LIMIT: usize = 256;
/// The program requests the response to the command.
const RESPONSE: u32 = 0x4000_0000;
/// The flags that must be zero.
const RESERVED: u32 = 0x1F00_0000;

/// The instruction `DIAGNOSE`.
#[derive(Clone, Copy, Debug)]
pub struct Diagnose;

impl<A: Arch> Feature<A> for Diagnose {
    fn name(&self) -> &'static str {
        "diagnose"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Opcode::One(0x83), "DIAG", diagnose);
    }
}

/// `DIAG`: does the function whose number is the operand address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn diagnose<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    match cpu.address(op.a2) as u32 {
        COMMAND => operator_command(cpu, op.r1, op.r3),
        _ => Err(ProgramCode::SPECIFICATION.into()),
    }
}

/// Does a command of the operator.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `text`: this register contains the real address of the command. The next register
///   contains the real address of the area for the response.
/// - `length`: this register contains flags and the length of the command. It becomes zero.
///   The next register contains the length of the area. It becomes the length of the
///   response, or the number of characters that do not fit.
fn operator_command<A: Arch>(
    cpu: &mut Cpu<A>,
    text: Register,
    length: Register,
) -> Result<(), Trap> {
    let flags: u32 = cpu.register(length);
    let size = (flags & 0x00FF_FFFF) as usize;
    let wants_response = flags & RESPONSE != 0;
    let (first, second) = (text.index(), length.index());
    let is_pair_invalid = first.abs_diff(second) == 1 || first == 15 || second == 15;
    if flags & RESERVED != 0 || size > COMMAND_LIMIT || wants_response && is_pair_invalid {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if size == 0 {
        cpu.stop(Exit::Unsupported("DIAGNOSE that stops the CPU"));
        return Ok(());
    }

    let mut command = [0; COMMAND_LIMIT];
    let command = &mut command[..size];
    cpu.fetch_bytes(Space::REAL.at(cpu.register::<u32>(text).into()), command)?;
    let Some(response) = cpu.observer.command(&code_page::to_host(command)) else {
        return Err(ProgramCode::SPECIFICATION.into());
    };

    cpu.psw.condition = 0;
    if wants_response {
        let (area, limit) = (text.next(), length.next());
        let (mut address, room): (u32, u32) = (cpu.register(area), cpu.register(limit));
        let response = code_page::to_guest(&response);
        let fits = response.len().min(room as usize);
        for part in response[..fits].chunks(STORE_LIMIT) {
            cpu.store_bytes(Space::REAL.at(address.into()), part)?;
            address = address.wrapping_add(part.len() as u32);
        }
        let rest = response.len() - fits;
        cpu.set_register(limit, if rest == 0 { response.len() } else { rest } as u32);
        cpu.psw.condition = (rest != 0).into();
    }
    cpu.set_register(length, 0_u32);
    Ok(())
}
