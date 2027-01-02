// SPDX-License-Identifier: QPL-1.0
// QDIO.C       (C) Copyright Jan Jaeger, 2003-2012
//              (C) Copyright Harold Grovesteen, 2011
// QETH.H       (C) Copyright Jan Jaeger,   2010-2012
// Translated to Rust from qdio.c and qeth.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions for the data queues of a device.

use std::sync::Arc;

use hh_channel::{QueueControl, StateChange, Subchannel, SubchannelId};

use super::subchannel::{NOT_OPERATIONAL, SUBCHANNEL, named_subchannel};
use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre, RrfA, Rsy, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use crate::program::{ProgramCode, Trap};

/// The name of the feature [`QueueBufferState`].
pub(super) const QUEUE_BUFFER_STATE: &str = "queue-buffer-state";
/// The name of the feature [`ThinInterruption`].
pub(super) const THIN_INTERRUPTION: &str = "thin-interruption";

/// The instruction that tells a device to examine its data queues.
#[derive(Clone, Copy, Debug)]
pub struct QueuedDirectIo;

impl<A: Arch> Feature<A> for QueuedDirectIo {
    fn name(&self) -> &'static str {
        "queued-direct-io"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["subchannel-control"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB274), "SIGA", signal_adapter);
    }
}

/// The instructions that examine and change the states of many buffers.
#[derive(Clone, Copy, Debug)]
pub struct QueueBufferState;

impl Feature<ZArch> for QueueBufferState {
    fn name(&self) -> &'static str {
        QUEUE_BUFFER_STATE
    }

    fn requires(&self) -> &'static [&'static str] {
        &["queued-direct-io"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB99C), "EQBS", extract_queue_buffer_state);
        set.add(Six(0xEB, 0x8A), "SQBS", set_queue_buffer_state);
    }
}

/// The interruptions for data queues after which the program does not test the subchannel. The
/// program selects them with `CHANNEL SUBSYSTEM CALL`.
#[derive(Clone, Copy, Debug)]
pub struct ThinInterruption;

impl Feature<ZArch> for ThinInterruption {
    fn name(&self) -> &'static str {
        THIN_INTERRUPTION
    }

    fn requires(&self) -> &'static [&'static str] {
        &["queued-direct-io", "channel-subsystem-call"]
    }

    fn install(&self, _set: &mut Installer<ZArch>) {}
}

/// The instruction that clears the summary of the vector interruptions.
#[derive(Clone, Copy, Debug)]
pub struct VectorSummary;

impl Feature<ZArch> for VectorSummary {
    fn name(&self) -> &'static str {
        "vector-summary"
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB265), "SVS", set_vector_summary);
    }
}

/// Returns the token that the program can use in place of the name of a subchannel.
///
/// - `id`: the name of the subchannel.
pub(super) fn token_of(id: SubchannelId) -> u64 {
    (!id.word()).into()
}

/// Returns the subchannel whose token is in general register 1.
///
/// - `cpu`: the CPU.
fn subchannel_with_token<A: Arch>(cpu: &Cpu<A>) -> Option<Arc<Subchannel>> {
    let id = SubchannelId::from_word(!cpu.register::<u32>(SUBCHANNEL))?;
    cpu.channels().subchannel(id)
}

/// Returns the connection to the data queues of a subchannel. The result is `None` if it has
/// none, or if the program did not enable it.
///
/// - `subchannel`: the subchannel, if it exists.
fn enabled_queues(subchannel: Option<Arc<Subchannel>>) -> Option<Arc<QueueControl>> {
    subchannel.filter(|subchannel| subchannel.is_enabled())?.queues()
}

/// `SIGA`: tells a device that the program changed the states of buffers.
///
/// - `cpu`: the CPU that executes the instruction. General register 0 contains the function, and
///   general register 1 contains the subchannel. The device examines all its queues. Thus it
///   does not use the masks in general registers 2 and 3.
/// - `_op`: the instruction does not use its operand.
fn signal_adapter<A: Arch>(cpu: &mut Cpu<A>, _op: S) -> Result<(), Trap> {
    /// The device examines its output queues, with one or with many packets in a buffer.
    const START_OUTPUT: [u32; 2] = [0, 3];
    /// The device examines its input queues.
    const START_INPUT: u32 = 1;
    /// The device and the program see the same states. The emulator always does this.
    const SYNCHRONIZE: u32 = 2;
    /// General register 1 contains a token.
    const HAS_TOKEN: u32 = 0x80;
    /// The condition code if the queues are not active.
    const NOT_ACTIVE: u8 = 1;
    cpu.require_supervisor()?;
    let function: u32 = cpu.register(Register::new(0));
    let permits_token = cpu.instructions().has_feature(QUEUE_BUFFER_STATE);
    let has_token = permits_token && function & HAS_TOKEN != 0;
    let function = if permits_token { function & !HAS_TOKEN } else { function };
    let signals = match function {
        START_INPUT => true,
        SYNCHRONIZE => false,
        _ if START_OUTPUT.contains(&function) => true,
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    };
    let subchannel = if has_token { subchannel_with_token(cpu) } else { named_subchannel(cpu)? };
    cpu.psw.condition = match enabled_queues(subchannel) {
        None => NOT_OPERATIONAL,
        Some(queues) if !queues.is_active() => NOT_ACTIVE,
        Some(queues) => {
            if signals {
                queues.call();
            }
            0
        }
    };
    Ok(())
}

/// The registers of the two instructions for the states of buffers.
struct StateRegisters {
    /// The queue in the high half, and the buffer in the low half.
    position: Register,
    /// The number of buffers.
    count: Register,
}

/// Does an operation on the states of consecutive buffers. It stores the position of the next
/// buffer, the number of buffers that it did not use, and the condition code. The result is
/// `None` if the subchannel has no data queues.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `registers`: the registers.
/// - `operation`: the operation. It gets the queue, the first buffer and the number of buffers.
fn operate_on_states(
    cpu: &mut Cpu<ZArch>,
    registers: &StateRegisters,
    operation: impl FnOnce(&QueueControl, &Cpu<ZArch>, [u32; 3]) -> Option<StateChange>,
) -> Result<Option<StateChange>, Trap> {
    /// The number of buffers in a queue.
    const MOST_BUFFERS: u32 = 128;
    /// The condition code if there are no queues.
    const NO_QUEUES: u8 = 2;
    /// The reason if there are no queues.
    const DEVICE_ERROR: u8 = 3;
    cpu.require_supervisor()?;
    let Some(queues) = enabled_queues(subchannel_with_token(cpu)) else {
        cpu.psw.condition = NO_QUEUES;
        set_reason(cpu, registers.count, DEVICE_ERROR);
        return Ok(None);
    };
    let position: u64 = cpu.register(registers.position);
    let count = cpu.register::<u32>(registers.count).min(MOST_BUFFERS);
    let operands = [(position >> 32) as u32, position as u32, count];
    let change = operation(&queues, cpu, operands).ok_or(ProgramCode::SPECIFICATION)?;
    cpu.set_register(registers.position, change.next);
    cpu.set_register(registers.count, change.remaining);
    cpu.psw.condition = (change.remaining != 0).into();
    Ok(Some(change))
}

/// Stores the reason code of an operation in bits 24 to 31 of a register.
///
/// - `cpu`: the CPU.
/// - `register`: the register.
/// - `reason`: the reason code.
fn set_reason(cpu: &mut Cpu<ZArch>, register: Register, reason: u8) {
    let value = cpu.register::<u64>(register) & !(0xFF << 32);
    cpu.set_register(register, value | u64::from(reason) << 32);
}

/// `SQBS`: gives consecutive buffers a new state.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the token.
/// - `op`: the registers. The low byte of the address is the new state.
fn set_queue_buffer_state(cpu: &mut Cpu<ZArch>, op: Rsy) -> Result<(), Trap> {
    /// The device owns a buffer.
    const OWNED_BY_DEVICE: u8 = 32;
    /// A buffer had a different state.
    const INCOMPLETE: u8 = 96;
    let new = cpu.address(op.a2) as u8;
    let registers = StateRegisters { position: op.r1, count: op.r3 };
    let change = operate_on_states(cpu, &registers, |queues, cpu, [queue, first, count]| {
        queues.set_states(cpu.storage(), queue, first, count, new)
    })?;
    if let Some(change) = change {
        let reason = match change.remaining {
            _ if change.is_owned_by_device() => OWNED_BY_DEVICE,
            0 => 0,
            _ => INCOMPLETE,
        };
        set_reason(cpu, op.r3, reason);
    }
    Ok(())
}

/// `EQBS`: gets the state of a buffer, and counts the consecutive buffers with the same state.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the token.
/// - `op`: the registers. The instruction stores the state in the low byte of the second one.
fn extract_queue_buffer_state(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    let registers = StateRegisters { position: op.r1, count: op.r3 };
    let change = operate_on_states(cpu, &registers, |queues, cpu, [queue, first, count]| {
        queues.states(cpu.storage(), queue, first, count)
    })?;
    if let Some(change) = change {
        let value = cpu.register::<u64>(op.r2) & !0xFF;
        cpu.set_register(op.r2, value | u64::from(change.state));
        set_reason(cpu, op.r3, 0);
    }
    Ok(())
}

/// `SVS`: clears the summary of the vector interruptions.
///
/// - `cpu`: the CPU that executes the instruction. General register 1 contains the function.
/// - `op`: the registers. The result is in the register after the first operand.
fn set_vector_summary(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    /// The only function: clear the summary.
    const CLEAR: u32 = 3;
    cpu.require_supervisor()?;
    cpu.require_even(op.r1)?;
    if cpu.register::<u32>(Register::new(1)) != CLEAR {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    cpu.set_register(op.r1.next(), 0_u64);
    Ok(())
}
