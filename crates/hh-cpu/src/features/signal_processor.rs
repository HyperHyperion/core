// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The `SIGP` instruction, which sends signals to other CPUs.

use hh_processor::signals::{Order, Response, status};
use hh_processor::{Exit, ModeChange};

use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::features::FacilityOption;
use crate::format::{Register, Rs};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;
use crate::program::Trap;

/// The facility for the order that changes the architecture.
const Z_INSTALLED: u16 = 1;
/// The facility for the order that examines if a CPU executes instructions.
const RUNNING_STATUS: u16 = 9;
/// The order that changes the architecture.
const SET_ARCHITECTURE: u8 = 0x12;
/// The facility that has the vector registers.
const VECTOR: u16 = 129;

/// The `SIGP` instruction.
#[derive(Clone, Copy, Debug)]
pub struct SignalProcessor;

impl<A: Arch> Feature<A> for SignalProcessor {
    fn name(&self) -> &'static str {
        "signal-processor"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xAE), "SIGP", signal_processor);
    }
}

/// The sense-running-status facility. `SIGP` examines its facility bit.
#[derive(Clone, Copy, Debug)]
pub struct SenseRunningStatus;

impl Feature<ZArch> for SenseRunningStatus {
    fn name(&self) -> &'static str {
        "sense-running-status"
    }

    fn facilities(&self) -> &'static [u16] {
        &[RUNNING_STATUS]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["signal-processor"]
    }

    fn install(&self, _set: &mut Installer<ZArch>) {}
}

/// The facility of an ESA/390 machine that can change to z/Architecture.
pub const Z_ARCHITECTURE_MODE: FacilityOption<Z_INSTALLED> = FacilityOption("z-architecture-mode");

/// `SIGP`: sends a signal to a CPU.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low byte of the operand address is the order code. `r3` contains
///   the address of the other CPU. `r1` receives the status. `r1`, or the register after it
///   if `r1` is even, contains the parameter.
fn signal_processor<A: Arch>(cpu: &mut Cpu<A>, op: Rs) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let code = cpu.address(op.a2) as u8;
    let parameter: u64 = cpu.register(Register::new(op.r1.number() | 1));
    let response = if code == SET_ARCHITECTURE && cpu.instructions().has_facility(Z_INSTALLED) {
        change_mode(cpu, parameter as u8)
    } else {
        send(cpu, code, cpu.register(op.r3), parameter)
    };
    cpu.psw.condition = match response {
        Response::Accepted => 0,
        Response::Status(bits) => {
            cpu.set_register(op.r1, bits);
            1
        }
        Response::Busy => 2,
        Response::NotOperational => 3,
    };
    // The signal can be for this CPU.
    cpu.examine_timers();
    Ok(())
}

/// Requests that the machine changes the architecture of all CPUs, and returns the response.
///
/// - `cpu`: the CPU that sends the signal.
/// - `code`: the code of the change.
fn change_mode<A: Arch>(cpu: &mut Cpu<A>, code: u8) -> Response {
    let change = match (code, A::PSW_SIZE) {
        _ if !cpu.port.is_alone() => return Response::Status(status::INCORRECT_STATE),
        (0, 16) => ModeChange::ToEsa390,
        (1, 8) => ModeChange::ToZArchitecture,
        (2, 8) => ModeChange::ToZArchitectureAgain,
        _ => return Response::Status(status::INVALID_PARAMETER),
    };
    cpu.stop(Exit::ChangeMode(change));
    Response::Accepted
}

/// Sends a signal, and returns the response.
///
/// - `cpu`: the CPU that sends the signal.
/// - `code`: the order code.
/// - `to`: the address of the CPU that receives the signal.
/// - `parameter`: the parameter.
fn send<A: Arch>(cpu: &Cpu<A>, code: u8, to: u16, parameter: u64) -> Response {
    let is_z = A::PSW_SIZE == 16;
    let has_facility = |bit| cpu.instructions().has_facility(bit);
    // The storage area that a parameter contains. The number of low bits that are not a part
    // of its address is `bits`.
    let area = |bits: u32| (parameter & 0x7FFF_FFFF) >> bits << bits;
    let send_to_area = |order: Order, address: u64, length: u64| {
        let is_invalid = address.checked_add(length).is_none_or(|end| end > cpu.storage().size());
        // If the CPU does not exist or is not stopped, this is the more important error.
        if is_invalid && matches!(cpu.port.sense_running(to), Response::Status(_)) {
            return Response::Status(status::INVALID_PARAMETER);
        }
        cpu.port.order(to, order)
    };

    match code {
        0x01 => cpu.port.sense(to),
        0x02 => cpu.port.external_call(to),
        0x03 => cpu.port.emergency(to, None),
        0x04 => cpu.port.order(to, Order::Start),
        0x05 => cpu.port.order(to, Order::Stop),
        0x06 => cpu.port.order(to, Order::Restart),
        0x09 => cpu.port.order(to, Order::StopAndStoreStatus),
        // The S/370 program resets also reset the channels of the CPU.
        0x07 | 0x0A if !A::HAS_31_BIT_MODE => cpu.port.order(to, Order::InitialReset),
        0x08 if !A::HAS_31_BIT_MODE => cpu.port.order(to, Order::Reset),
        0x0B => cpu.port.order(to, Order::InitialReset),
        0x0C => cpu.port.order(to, Order::Reset),
        0x0D => {
            let address = area(A::PREFIX_SIZE.trailing_zeros());
            send_to_area(Order::SetPrefix(address), address, A::PREFIX_SIZE)
        }
        0x0E => send_to_area(Order::StoreStatus(area(9)), area(9), 0x200),
        0x11 if A::HAS_31_BIT_MODE && !is_z => {
            let first = area(9);
            match extended_area(cpu, first) {
                Some(second) => {
                    send_to_area(Order::StoreExtendedStatus(first, second), second, 0x1000)
                }
                None => Response::Status(status::INVALID_PARAMETER),
            }
        }
        0x13 if is_z => cpu.port.emergency(to, Some(parameter as u16)),
        0x15 if has_facility(RUNNING_STATUS) => cpu.port.sense_running(to),
        0x17 if has_facility(VECTOR) => {
            if parameter & 0x3FF != 0 {
                return Response::Status(status::INVALID_PARAMETER);
            }
            send_to_area(Order::StoreAdditionalStatus(parameter), parameter, 0x400)
        }
        _ => match cpu.port.sense_running(to) {
            Response::NotOperational => Response::NotOperational,
            _ => Response::Status(status::INVALID_ORDER),
        },
    }
}

/// Returns the address of the second area for the extended status, or `None` if it is zero or
/// main storage does not contain the first area.
///
/// - `cpu`: the CPU that sends the signal.
/// - `first`: the address of the first area.
fn extended_area<A: Arch>(cpu: &Cpu<A>, first: u64) -> Option<u64> {
    /// The place of the address in the first area.
    const ADDRESS: u64 = 212;
    cpu.storage().load::<u64>(first + 0x1F8).ok()?;
    let address = cpu.storage().load::<u32>(first + ADDRESS).ok()? & 0x7FFF_F000;
    (address != 0).then_some(address.into())
}
