// SPDX-License-Identifier: QPL-1.0

//! The state of a CPU in a form that does not depend on the architecture.

use std::sync::Arc;

use crate::signals::Port;
use crate::system::System;

/// A change of the architecture that a guest requested with `SIGP`. It applies to all CPUs of
/// the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeChange {
    /// From z/Architecture to ESA/390. Each CPU keeps a copy of the state that ESA/390 does
    /// not have.
    ToEsa390,
    /// From ESA/390 to z/Architecture.
    ToZArchitecture,
    /// As [`ModeChange::ToZArchitecture`], but the CPUs that did not request the change get
    /// the copy of their state again.
    ToZArchitectureAgain,
}

/// The z/Architecture state that a CPU keeps while it is in ESA/390.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapturedState {
    /// The PSW.
    pub psw: [u8; 16],
    /// The high halves of the control registers.
    pub control: [u32; 16],
}

/// The state of a CPU, when it moves to a CPU of a different architecture.
#[derive(Debug)]
pub struct CpuState {
    /// The PSW in the z/Architecture format.
    pub psw: [u8; 16],
    /// The CPU is in the stopped state.
    pub is_stopped: bool,
    /// The general registers.
    pub general: [u64; 16],
    /// The control registers.
    pub control: [u64; 16],
    /// The access registers.
    pub access: [u32; 16],
    /// The vector registers, which contain the floating-point registers.
    pub vector: [u128; 32],
    /// The floating-point-control register.
    pub float_control: u32,
    /// The absolute address of the prefix area.
    pub prefix: u64,
    /// The programmable field of the clock.
    pub programmable_field: u16,
    /// The clock comparator.
    pub clock_comparator: u64,
    /// The CPU timer.
    pub cpu_timer: i64,
    /// The state from before the last change to ESA/390.
    pub captured: CapturedState,
    /// The number of instructions that the CPU completed or tried.
    pub instruction_count: u64,
    /// The signals that the CPU did not process.
    pub port: Port,
    /// The data that all CPUs of the machine share.
    pub system: Arc<System>,
}

impl CpuState {
    /// Changes the state as the `SIGP` order tells.
    ///
    /// - `change`: the change.
    /// - `is_sender`: this CPU requested the change.
    pub fn change_mode(&mut self, change: ModeChange, is_sender: bool) {
        /// The size of the prefix area in z/Architecture.
        const PREFIX_SIZE: u64 = 0x2000;
        self.prefix &= !(PREFIX_SIZE - 1);
        match change {
            ModeChange::ToEsa390 => {
                let control = self.control.map(|register| (register >> 32) as u32);
                self.captured = CapturedState { psw: self.psw, control };
                self.control = self.control.map(|register| register & 0xFFFF_FFFF);
            }
            ModeChange::ToZArchitectureAgain if !is_sender => {
                self.psw = self.captured.psw;
                for (register, high) in self.control.iter_mut().zip(self.captured.control) {
                    *register |= u64::from(high) << 32;
                }
            }
            ModeChange::ToZArchitecture | ModeChange::ToZArchitectureAgain => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use hh_channel::ChannelMode;
    use hh_storage::{MainStorage, PAGE_SIZE};

    use super::*;
    use crate::signals::SignalGroup;

    /// Makes a state in which all control registers have the same value.
    fn state() -> CpuState {
        let storage = MainStorage::new(PAGE_SIZE).unwrap();
        let system = Arc::new(System::new(Arc::new(storage), ChannelMode::ZArchitecture));
        CpuState {
            psw: [7; 16],
            is_stopped: true,
            general: [1 << 40; 16],
            control: [0x1234_5678_9ABC_DEF0; 16],
            access: [0; 16],
            vector: [0; 32],
            float_control: 0,
            prefix: 0x7000,
            programmable_field: 0,
            clock_comparator: 0,
            cpu_timer: 0,
            captured: CapturedState::default(),
            instruction_count: 0,
            port: SignalGroup::join(&system.signals, 0),
            system,
        }
    }

    #[test]
    fn only_the_other_cpus_get_their_state_again() {
        for (change, is_sender, restores) in [
            (ModeChange::ToZArchitecture, false, false),
            (ModeChange::ToZArchitectureAgain, true, false),
            (ModeChange::ToZArchitectureAgain, false, true),
        ] {
            let mut state = state();
            state.change_mode(ModeChange::ToEsa390, is_sender);
            assert_eq!((state.prefix, state.control[3]), (0x6000, 0x9ABC_DEF0));
            state.psw = [9; 16];
            state.change_mode(change, is_sender);
            let expected =
                if restores { ([7; 16], 0x1234_5678_9ABC_DEF0) } else { ([9; 16], 0x9ABC_DEF0) };
            assert_eq!((state.psw, state.control[3]), expected);
            assert_eq!(state.general[3], 1 << 40);
        }
    }
}
