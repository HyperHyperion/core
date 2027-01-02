// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// EXTERNAL.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from cpu.c and external.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The orders that a CPU receives from other CPUs, and the status that it writes to main
//! storage.

use hh_processor::signals::{Activity, Order};
use hh_processor::{Exit, Processor};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::psw::Psw;
use crate::transaction::Abort;

/// The bits of the system mask that permit I/O and external interruptions.
const INTERRUPTIBLE: u8 = 0x03;
/// The place of the architecture number in main storage.
const ARCHITECTURE_NUMBER: u64 = 163;
/// The place where z/Architecture writes the status, in main storage.
pub(crate) const LONG_STATUS: u64 = 0x1200;
/// The facility for the breaking-event address in the status.
const BREAKING_EVENT: u16 = 193;

/// The place of each field in the status.
mod long {
    pub const FLOAT_REGISTERS: u64 = 0;
    pub const GENERAL_REGISTERS: u64 = 128;
    pub const PSW: u64 = 256;
    pub const PREFIX: u64 = 280;
    pub const FLOAT_CONTROL: u64 = 284;
    pub const PROGRAMMABLE_FIELD: u64 = 292;
    pub const CPU_TIMER: u64 = 296;
    pub const CLOCK_COMPARATOR: u64 = 304;
    pub const BREAKING_EVENT: u64 = 312;
    pub const ACCESS_REGISTERS: u64 = 320;
    pub const CONTROL_REGISTERS: u64 = 384;
}

/// The place of each field in the status of S/370 and ESA/390.
mod short {
    pub const CPU_TIMER: u64 = 216;
    pub const CLOCK_COMPARATOR: u64 = 224;
    pub const PSW: u64 = 256;
    pub const PREFIX: u64 = 264;
    pub const ACCESS_REGISTERS: u64 = 288;
    pub const FLOAT_REGISTERS: u64 = 352;
    pub const GENERAL_REGISTERS: u64 = 384;
    pub const CONTROL_REGISTERS: u64 = 448;
}

/// The place of the floating-point-control register after 16 floating-point registers.
const EXTENDED_FLOAT_CONTROL: u64 = 128;

impl<A: Arch> Cpu<A> {
    /// Does the order in the mailbox of this CPU.
    pub(crate) fn perform_order(&mut self) {
        if let Some(order) = self.port.take_order() {
            self.abort_between_instructions(Abort::OTHER);
            match order {
                Order::Start if self.halt == Some(Exit::Stopped) => self.start(),
                Order::Start => {}
                Order::Stop => self.enter_stopped_state(),
                Order::Restart => self.restart(),
                Order::StopAndStoreStatus => {
                    self.enter_stopped_state();
                    let is_long = A::PSW_SIZE == 16;
                    self.store_status(if is_long { LONG_STATUS } else { 0 });
                    if A::HAS_31_BIT_MODE {
                        self.write_status(ARCHITECTURE_NUMBER, &[u8::from(is_long)]);
                    }
                }
                Order::InitialReset => self.initial_reset(),
                Order::Reset => self.reset(),
                Order::SetPrefix(address) => {
                    self.set_prefix(address);
                    self.purge_after_request();
                }
                Order::StoreStatus(address) => self.store_status(address),
                Order::StoreAdditionalStatus(address) => {
                    self.store_vector_registers(address);
                }
                Order::StoreExtendedStatus(address, float_address) => {
                    self.store_status(address);
                    self.store_float_registers(float_address, 1);
                    let control = u128::from(self.float_control.0) << 96;
                    let place = float_address + EXTENDED_FLOAT_CONTROL;
                    self.write_status(place, &control.to_be_bytes());
                }
            }
        }
        self.port.complete_order();
    }

    /// Stops the CPU until the operator or a different CPU starts it.
    pub(crate) fn enter_stopped_state(&mut self) {
        self.stop(Exit::Stopped);
        self.port.set_operating(false);
    }

    /// Tells the other CPUs the data that decide about a conditional emergency signal.
    #[inline]
    pub(crate) fn publish_activity(&self) {
        let is_waiting = self.psw.has_state(Psw::WAIT);
        self.port.publish(Activity {
            is_receptive: self.psw.system_mask & INTERRUPTIBLE != INTERRUPTIBLE
                || is_waiting && self.psw.address != 0,
            is_waiting,
            spaces: [self.control[4] as u16, self.control[3] as u16],
        });
    }

    /// Writes the vector registers to main storage. The result is false if this is not possible.
    ///
    /// - `address`: the absolute address.
    pub(crate) fn store_vector_registers(&self, address: u64) -> bool {
        let registers = self.vector.map(|vector| vector.bits().to_be_bytes());
        self.storage.write(address, registers.as_flattened()).is_ok()
    }

    /// Writes a part of the status to main storage.
    ///
    /// - `address`: the absolute address.
    /// - `bytes`: the contents.
    fn write_status(&self, address: u64, bytes: &[u8]) {
        // The sender of the order examined the address. Thus an error can occur only if main
        // storage has less than 8K bytes.
        let _ = self.storage.write(address, bytes);
    }

    /// Writes the status of the CPU to main storage.
    ///
    /// - `origin`: the absolute address of the area. It has 512 bytes.
    pub(crate) fn store_status(&self, origin: u64) {
        let write = |offset, bytes: &[u8]| self.write_status(origin + offset, bytes);
        let access = self.access.map(u32::to_be_bytes);
        let (timer, comparator) = (self.cpu_timer(), self.clock_comparator());
        let prefix = (self.prefix as u32).to_be_bytes();

        if A::PSW_SIZE == 16 {
            self.store_float_registers(origin + long::FLOAT_REGISTERS, 1);
            write(long::GENERAL_REGISTERS, self.general.map(u64::to_be_bytes).as_flattened());
            write(long::PSW, &self.psw());
            write(long::PREFIX, &prefix);
            write(long::FLOAT_CONTROL, &self.float_control.0.to_be_bytes());
            write(long::PROGRAMMABLE_FIELD, &u32::from(self.programmable_field).to_be_bytes());
            write(long::CPU_TIMER, &timer.to_be_bytes());
            write(long::CLOCK_COMPARATOR, &(comparator >> 8).to_be_bytes());
            if self.instructions().has_facility(BREAKING_EVENT) {
                write(long::BREAKING_EVENT, &self.breaking_event.to_be_bytes());
            }
            write(long::ACCESS_REGISTERS, access.as_flattened());
            write(long::CONTROL_REGISTERS, self.control.map(u64::to_be_bytes).as_flattened());
        } else {
            let low = |registers: [u64; 16]| registers.map(|value| (value as u32).to_be_bytes());
            write(short::CPU_TIMER, &timer.to_be_bytes());
            write(short::CLOCK_COMPARATOR, &comparator.to_be_bytes());
            write(short::PSW, &self.psw());
            write(short::PREFIX, &prefix);
            if A::HAS_31_BIT_MODE {
                write(short::ACCESS_REGISTERS, access.as_flattened());
            }
            self.store_float_registers(origin + short::FLOAT_REGISTERS, 2);
            write(short::GENERAL_REGISTERS, low(self.general).as_flattened());
            write(short::CONTROL_REGISTERS, low(self.control).as_flattened());
        }
    }

    /// Writes floating-point registers to main storage.
    ///
    /// - `address`: the absolute address.
    /// - `step`: 1 for all 16 registers, or 2 for the registers 0, 2, 4 and 6.
    fn store_float_registers(&self, address: u64, step: u8) {
        let count = if step == 1 { 16 } else { 8 };
        for (place, number) in (address..).step_by(8).zip((0..count).step_by(step.into())) {
            let value: u64 = self.float_register(Register::new(number));
            self.write_status(place, &value.to_be_bytes());
        }
    }
}
