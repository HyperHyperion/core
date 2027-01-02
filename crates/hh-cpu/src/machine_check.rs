// SPDX-License-Identifier: QPL-1.0
// MACHCHK.C    (C) Copyright Jan Jaeger, 2000-2012
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from machchk.c and cpu.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Machine-check interruptions. The only source is the channel subsystem, which has a report
//! about a device or a channel path.

use hh_channel::ChannelMode;

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::psw::Psw;
use crate::signals::LONG_STATUS;
use crate::transaction::Abort;

/// The bit of control register 14 that permits the interruption for a channel report.
const CHANNEL_REPORT_MASK: u64 = 0x1000_0000;
/// The place of the interruption code in the prefix area.
const INTERRUPTION_CODE: u64 = 0xE8;
/// The place of the external damage code in the prefix area. It is always zero.
const DAMAGE_CODE: u64 = 0xF4;
/// The place of the address of the error in the prefix area. It is always zero.
/// It has 4 bytes in ESA/390, and 8 bytes in z/Architecture.
const FAILING_ADDRESS: u64 = 0xF8;
/// The place of the address of the save area for vector registers.
const VECTOR_AREA: u64 = 0x11B0;
/// The save area starts on a multiple of this number.
const VECTOR_AREA_ALIGNMENT: u64 = 1024;
/// The facility for vector registers.
const VECTOR: u16 = 129;

/// The bits of the interruption code.
mod code {
    /// A channel report is pending.
    pub const CHANNEL_REPORT: u64 = 1 << 54;
    /// All parts of the old PSW are correct.
    const PSW: u64 = 0xF << 40;
    /// The vector registers are in their save area.
    pub const VECTOR_REGISTERS: u64 = 1 << 38;
    /// The floating-point, the general and the control registers are in the save area.
    const REGISTERS: u64 = 7 << 34;
    /// Main storage is correct.
    const STORAGE: u64 = 1 << 32;
    /// The access registers are in the save area.
    const ACCESS_REGISTERS: u64 = 1 << 30;
    /// The TOD programmable register is in the save area.
    pub const PROGRAMMABLE_REGISTER: u64 = 1 << 21;
    /// The floating-point control is in the save area.
    const FLOAT_CONTROL: u64 = 1 << 20;
    /// The report is not about an error.
    const ANCILLARY: u64 = 1 << 19;
    /// The CPU timer and the clock comparator are in the save area.
    const TIMERS: u64 = 3 << 16;
    /// The bits that are the same in all architectures.
    pub const USUAL: u64 =
        PSW | REGISTERS | STORAGE | ACCESS_REGISTERS | FLOAT_CONTROL | ANCILLARY | TIMERS;
}

impl<A: Arch> Cpu<A> {
    /// Returns true if there is a new channel report and the program permits the interruption.
    pub(crate) fn has_machine_check(&self) -> bool {
        A::CHANNELS != ChannelMode::System370
            && self.channels().has_new_report()
            && self.psw.has_state(Psw::MACHINE_CHECK)
            && self.control[14] & CHANNEL_REPORT_MASK != 0
    }

    /// Does a machine-check interruption if there is a new channel report and the program
    /// permits it. It returns true if an interruption occurred.
    pub(crate) fn take_machine_check(&mut self) -> bool {
        if !self.has_machine_check() || !self.channels().accept_report() {
            return false;
        }
        self.abort_between_instructions(Abort::MACHINE_CHECK);
        let is_long = A::PSW_SIZE == 16;
        self.store_status(self.prefix + if is_long { LONG_STATUS } else { 0 });
        let mut code = code::CHANNEL_REPORT | code::USUAL;
        if is_long {
            code |= code::PROGRAMMABLE_REGISTER;
            if self.save_vector_registers() {
                code |= code::VECTOR_REGISTERS;
            }
        }
        self.store_in_prefix(INTERRUPTION_CODE, code);
        self.store_in_prefix(DAMAGE_CODE, 0_u32);
        self.store_bytes_in_prefix(FAILING_ADDRESS, &[0; 8][..A::PSW_SIZE / 2]);
        if let Err(trap) = self.exchange_psw(A::MACHINE_CHECK) {
            self.program_interruption(trap);
        }
        true
    }

    /// Writes the vector registers to the area that the program prepared. The result is false
    /// if there is no area.
    fn save_vector_registers(&self) -> bool {
        let area = self.storage.load::<u64>(self.prefix + VECTOR_AREA).unwrap_or(0);
        let area = area & !(VECTOR_AREA_ALIGNMENT - 1);
        area != 0 && self.instructions().has_facility(VECTOR) && self.store_vector_registers(area)
    }
}
