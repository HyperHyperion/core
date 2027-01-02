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
//! This version contains the function for commands of the operator, and the function that starts
//! a program again. Each different function causes a specification exception.

use hh_processor::system::LoadDevice;
use hh_processor::{Exit, Restart, code_page};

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

/// The function that resets the machine and starts a program.
const LOAD: u32 = 0x308;
/// The function was successful.
const LOAD_SUCCESS: u32 = 0x001;
/// The machine has no data about the program load.
const LOAD_NO_DATA: u32 = 0x102;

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
        LOAD => program_load(cpu, op.r1, op.r3),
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

/// Starts a program again, or reads or changes the description of the program load.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `area`: this register contains the real address of the description. The next register
///   receives the result.
/// - `function`: this register contains the number of the function.
fn program_load<A: Arch>(cpu: &mut Cpu<A>, area: Register, function: Register) -> Result<(), Trap> {
    let function: u32 = cpu.register(function);
    match function {
        // The two types of reset are different only for the registers of the other CPUs.
        0 | 1 => cpu.stop(Exit::Restart(Restart::Storage)),
        // Linux uses function 4, which also keeps main storage for a dump, as the usual function.
        3 | 4 | 7 => match cpu.system().load_device() {
            Some(source) => {
                let clear = function == 3;
                cpu.stop(Exit::Restart(Restart::Device { source, clear }));
            }
            None => return Err(ProgramCode::SPECIFICATION.into()),
        },
        5 | 6 => {
            let address = cpu.address_register(area);
            if !area.index().is_multiple_of(2) || !address.is_multiple_of(0x1000) {
                return Err(ProgramCode::SPECIFICATION.into());
            }
            let result = if function == 5 { select(cpu, address) } else { describe(cpu, address) }?;
            cpu.set_register(area.next(), result);
        }
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    }
    Ok(())
}

/// The description of a program load from a device. It contains the length of all data, the
/// length of the part after the first eight bytes, and the fields below.
type Description = [u8; 200];
/// The place of the type of the device.
const TYPE: usize = 12;
/// The type for a device that uses channel programs.
const CHANNEL_DEVICE: u8 = 2;
/// The place of the load parameter.
const PARAMETER: usize = 16;
/// The place of the subchannel set. The device number is after it.
const DEVICE: usize = 109;

/// Writes the description of the last program load. The result is a return code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the real address of the area.
fn describe<A: Arch>(cpu: &mut Cpu<A>, address: u64) -> Result<u32, Trap> {
    let Some(LoadDevice { set, number }) = cpu.system().load_device() else {
        return Ok(LOAD_NO_DATA);
    };
    let mut description: Description = [0; _];
    let length = description.len() as u32;
    description[..4].copy_from_slice(&length.to_be_bytes());
    description[8..12].copy_from_slice(&(length - 8).to_be_bytes());
    description[TYPE] = CHANNEL_DEVICE;
    description[PARAMETER..][..8].copy_from_slice(&cpu.system().service.load_parameter());
    description[DEVICE] = set;
    description[DEVICE + 1..][..2].copy_from_slice(&number.to_be_bytes());
    cpu.store_bytes(Space::REAL.at(address), &description)?;
    Ok(LOAD_SUCCESS)
}

/// Selects the device and the parameter for the next program load. The result is a return code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the real address of the description.
fn select<A: Arch>(cpu: &mut Cpu<A>, address: u64) -> Result<u32, Trap> {
    let mut description: Description = [0; _];
    cpu.fetch_bytes(Space::REAL.at(address), &mut description)?;
    if description[TYPE] != CHANNEL_DEVICE {
        return Ok(LOAD_NO_DATA);
    }
    let [set, high, low] = [0, 1, 2].map(|index| description[DEVICE + index]);
    let device = LoadDevice { set: set & 7, number: u16::from_be_bytes([high, low]) };
    cpu.system().set_load_device(Some(device));
    let parameter = code_page::to_host(&description[PARAMETER..][..8]);
    cpu.system().service.set_load_parameter(parameter.trim_end_matches([' ', '\0']));
    Ok(LOAD_SUCCESS)
}
