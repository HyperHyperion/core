// SPDX-License-Identifier: QPL-1.0

//! Moves the state of a CPU to a CPU of a different architecture.

use hh_processor::{CpuState, Exit, Processor};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::psw::Psw;
use crate::vector::Vector;

impl<A: Arch> Cpu<A> {
    /// Returns the state of the CPU.
    pub(crate) fn save(self) -> CpuState {
        let mut psw = [0; 16];
        A::encode_psw(&self.psw, self.length, &mut psw);
        if let (8, Some(short)) = (A::PSW_SIZE, psw.first_chunk()) {
            psw = Psw::lengthen(short);
        }
        CpuState {
            psw,
            is_stopped: self.halt == Some(Exit::Stopped),
            general: self.general,
            control: self.control,
            access: self.access,
            vector: self.vector.map(Vector::bits),
            float_control: self.float_control.0,
            prefix: self.prefix,
            programmable_field: self.programmable_field,
            clock_comparator: self.clock_comparator(),
            cpu_timer: self.cpu_timer(),
            captured: self.captured,
            instruction_count: self.count,
            port: self.port,
            system: self.system,
        }
    }

    /// Replaces the state of the CPU. If the PSW is not valid in this architecture, the CPU
    /// does a program interruption.
    ///
    /// - `state`: the new state.
    pub(crate) fn replace_state(&mut self, state: CpuState) {
        self.reset();
        self.general = state.general;
        self.control = state.control;
        self.access = state.access;
        self.vector = state.vector.map(Vector::from_bits);
        self.float_control.0 = state.float_control;
        self.prefix = state.prefix;
        self.forget_accesses();
        self.programmable_field = state.programmable_field;
        self.set_clock_comparator(state.clock_comparator);
        self.set_cpu_timer(state.cpu_timer);
        self.captured = state.captured;
        self.count = state.instruction_count;
        self.port = state.port;
        self.system = state.system;

        let psw = if A::PSW_SIZE == 8 {
            let mut bytes = [0; 16];
            bytes[..8].copy_from_slice(&Psw::shorten(&state.psw));
            A::decode_psw(&bytes)
        } else {
            A::decode_psw(&state.psw)
        };
        if state.is_stopped {
            // Usually a restart replaces this PSW. Thus do not examine it here.
            self.psw = psw.0;
        } else if let Err(trap) = self.replace_psw(psw) {
            self.program_interruption(trap);
        }
    }
}
