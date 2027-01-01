// SPDX-License-Identifier: QPL-1.0
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// CLOCK.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esame.c and clock.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The TOD-clock-steering facility: the `PTFF` instruction.

use hh_processor::{ClockState, Episode};

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{E, Register};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};

/// The TOD-clock-steering facility.
#[derive(Clone, Copy, Debug)]
pub struct ClockSteering;

impl Feature<ZArch> for ClockSteering {
    fn name(&self) -> &'static str {
        "tod-clock-steering"
    }

    fn facilities(&self) -> &'static [u16] {
        &[28]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0x0104), "PTFF", perform_timing_function);
    }
}

/// The function codes of `PTFF`.
mod function {
    pub const QUERY_FUNCTIONS: u8 = 0;
    pub const QUERY_OFFSET: u8 = 1;
    pub const QUERY_STEERING: u8 = 2;
    pub const QUERY_PHYSICAL_CLOCK: u8 = 3;
    pub const QUERY_UTC: u8 = 4;
    pub const QUERY_USER_OFFSET: u8 = 5;
    pub const ADJUST_OFFSET: u8 = 64;
    pub const SET_OFFSET: u8 = 65;
    pub const SET_FINE_RATE: u8 = 66;
    pub const SET_GROSS_RATE: u8 = 67;
    pub const SET_USER_OFFSET: u8 = 69;

    /// The functions that this CPU has. Bit 0 on the left is for function 0.
    pub const ALL: u128 = {
        let codes = [
            QUERY_FUNCTIONS,
            QUERY_OFFSET,
            QUERY_STEERING,
            QUERY_PHYSICAL_CLOCK,
            QUERY_UTC,
            QUERY_USER_OFFSET,
            ADJUST_OFFSET,
            SET_OFFSET,
            SET_FINE_RATE,
            SET_GROSS_RATE,
            SET_USER_OFFSET,
        ];
        let (mut bits, mut index) = (0, 0);
        while index < codes.len() {
            bits |= 1 << 127 >> codes[index];
            index += 1;
        }
        bits
    };
}

/// The first function that changes the clock. Only a control program can use it and the
/// functions after it.
const FIRST_CONTROL_FUNCTION: u8 = function::ADJUST_OFFSET;
/// The size of the UTC information block.
const UTC_BLOCK_SIZE: usize = 256;

/// `PTFF`: gives information about the clock, or changes it.
///
/// - `cpu`: the CPU that executes the instruction. Register 0 contains the function code,
///   and register 1 contains the address of the parameter block.
/// - `_op`: no operands.
fn perform_timing_function(cpu: &mut Cpu<ZArch>, _op: E) -> Result<(), Trap> {
    let code: u8 = cpu.register(Register::new(0));
    // This is also true if the high bit of the code is not zero.
    if function::ALL.checked_shl(code.into()).is_none_or(|bits| bits >> 127 == 0) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if code >= FIRST_CONTROL_FUNCTION {
        cpu.require_supervisor()?;
        change_clock(cpu, code)?;
    } else {
        let result = query(&cpu.clock().state(), code);
        cpu.store_bytes(cpu.register_operand(Register::new(1)), &result)?;
    }
    cpu.psw.condition = 0;
    Ok(())
}

/// Does a function that changes the clock.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `code`: the function code.
fn change_clock(cpu: &mut Cpu<ZArch>, code: u8) -> Result<(), Trap> {
    let block = cpu.register_operand(Register::new(1));
    match code {
        function::SET_FINE_RATE => {
            let rate = cpu.fetch(block)?;
            cpu.clock().steer(|episode| episode.fine_rate = rate);
        }
        function::SET_GROSS_RATE => {
            let rate = cpu.fetch(block)?;
            cpu.clock().steer(|episode| episode.gross_rate = rate);
        }
        _ => {
            let value = cpu.fetch(block)?;
            match code {
                function::ADJUST_OFFSET => cpu.clock().adjust_offset(value),
                function::SET_OFFSET => cpu.clock().set_difference(value),
                // The user part of the difference is always zero, because this CPU is not
                // in a virtual machine.
                _ => {}
            }
        }
    }
    cpu.examine_timers();
    Ok(())
}

/// Returns the parameter block for a function that gives information.
///
/// - `clock`: the parts of the clock.
/// - `code`: the function code.
fn query(clock: &ClockState, code: u8) -> Vec<u8> {
    let physical = clock.physical.to_be_bytes();
    let offsets = [clock.offset, clock.logical_offset, clock.steering.difference];
    let offsets = offsets.map(i64::to_be_bytes).concat();
    match code {
        function::QUERY_FUNCTIONS => function::ALL.to_be_bytes().to_vec(),
        function::QUERY_OFFSET => [&physical[..], &offsets].concat(),
        function::QUERY_USER_OFFSET => [&physical[..], &offsets, &[0; 8]].concat(),
        function::QUERY_STEERING => {
            let (old, new) = (&clock.steering.old, &clock.steering.new);
            [&physical[..], &encode_episode(old), &encode_episode(new)].concat()
        }
        function::QUERY_PHYSICAL_CLOCK => physical.to_vec(),
        // The block contains zeros if no time protocol controls the clock.
        _ => vec![0; UTC_BLOCK_SIZE],
    }
}

/// Returns an episode in the format of a parameter block.
///
/// - `episode`: the episode.
fn encode_episode(episode: &Episode) -> Vec<u8> {
    let (start, base) = (episode.start.to_be_bytes(), episode.base.to_be_bytes());
    let (fine, gross) = (episode.fine_rate.to_be_bytes(), episode.gross_rate.to_be_bytes());
    [&start[..], &base, &fine, &gross].concat()
}
