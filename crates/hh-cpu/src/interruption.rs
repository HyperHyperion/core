// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Translated to Rust from cpu.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Interruptions, and the change of the PSW.

use hh_processor::{Event, Exit};

use crate::arch::{Arch, PswSlots};
use crate::cpu::Cpu;
use crate::interpretive::Leave;
use crate::operand::Operand;
use crate::program::{ProgramCode, Trap};
use crate::psw::{InvalidPsw, Psw};
use crate::transaction::{Abort, TRANSACTION_EVENT};

/// The place of the CPU address for an external interruption.
const EXTERNAL_SENDER: u64 = 0x84;
/// The place of the external interruption code in the prefix area.
const EXTERNAL_CODE: u64 = 0x86;
/// The place of the data-exception code in the prefix area.
const DATA_EXCEPTION_CODE: u64 = 0x90;
/// The place of the supervisor-call interruption code in the prefix area.
const SUPERVISOR_CALL_CODE: u64 = 0x88;
/// The place of the program interruption code in the prefix area.
const PROGRAM_CODE: u64 = 0x8C;
/// The place of the access identification for an exception.
const ACCESS_IDENTIFICATION: u64 = 0xA0;
/// The place of the register numbers of `MVPG` in the prefix area.
const OPERAND_IDENTIFICATION: u64 = 0xA2;

impl<A: Arch> Cpu<A> {
    /// Stores a number in the prefix area. Protection does not apply.
    ///
    /// - `offset`: the offset in the prefix area.
    /// - `value`: the number.
    pub(crate) fn store_in_prefix(&self, offset: u64, value: impl Operand) {
        // The prefix area can be outside main storage. The operator can cause
        // this error, and the guest cannot continue. Thus ignore the result: the
        // next PSW then comes from `load_from_prefix`, and is not valid.
        let _ = value.store(&self.storage, self.prefix_place(offset));
    }

    /// Stores bytes in the prefix area. Protection does not apply.
    ///
    /// - `offset`: the offset in the prefix area.
    /// - `bytes`: the bytes.
    pub(crate) fn store_bytes_in_prefix(&self, offset: u64, bytes: &[u8]) {
        // See `store_in_prefix` about the result.
        let _ = self.storage.write(self.prefix_place(offset), bytes);
    }

    /// Returns the place of a field of the prefix area in main storage.
    ///
    /// - `offset`: the offset in the prefix area.
    #[inline(always)]
    pub(crate) fn prefix_place(&self, offset: u64) -> u64 {
        match &self.host {
            None => self.prefix + offset,
            Some(host) => host.prefix_place(offset),
        }
    }

    /// Replaces the PSW and makes the necessary changes to the CPU state.
    ///
    /// If the PSW is not valid, the CPU contains it, and the instruction length
    /// is zero. The result is then a specification exception.
    ///
    /// - `psw`: the PSW, and whether it is valid.
    fn accept_psw(&mut self, (psw, valid): (Psw, Result<(), InvalidPsw>)) -> Result<(), Trap> {
        self.psw = psw;
        if valid.is_err() {
            self.length = 0;
            return Err(ProgramCode::SPECIFICATION.into());
        }
        self.update_halt();
        Ok(())
    }

    /// Calculates from the PSW if the CPU can execute instructions. Use this after
    /// each change of the PSW state or the system mask.
    fn update_halt(&mut self) {
        self.halt = self.halt_reason();
        self.attention = true;
    }

    /// Changes the system mask.
    ///
    /// - `mask`: the new mask. If it is not valid, the PSW contains it, and the
    ///   function returns a specification exception.
    pub fn set_system_mask(&mut self, mask: u8) -> Result<(), Trap> {
        self.psw.system_mask = mask;
        // A PSW in BC mode uses all bits of the mask.
        if A::stores_interruption_code(&self.psw) && mask & 0xB8 != 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        self.update_halt();
        Ok(())
    }

    /// Stops the CPU, because it cannot continue.
    ///
    /// - `reason`: the reason.
    pub(crate) fn stop(&mut self, reason: Exit) {
        self.halt = Some(reason);
        self.attention = true;
    }

    /// Returns the reason why the CPU cannot execute instructions with the
    /// current PSW, or `None` if it can.
    pub(crate) fn halt_reason(&self) -> Option<Exit> {
        if self.psw.has_state(Psw::WAIT) {
            Some(Exit::Wait { interruptible: A::is_interruptible(&self.psw) })
        } else {
            None
        }
    }

    /// Replaces the PSW for an instruction, such as `LPSWE`.
    ///
    /// - `psw`: the PSW, and whether it is valid.
    pub(crate) fn load_psw(&mut self, psw: (Psw, Result<(), InvalidPsw>)) -> Result<(), Trap> {
        self.breaking_event = self.psw.address.wrapping_sub(self.length.into());
        self.accept_psw(psw)
    }

    /// Replaces the PSW after a branch.
    ///
    /// - `psw`: the PSW, and whether it is valid.
    pub(crate) fn replace_psw(&mut self, psw: (Psw, Result<(), InvalidPsw>)) -> Result<(), Trap> {
        self.accept_psw(psw)
    }

    /// Stores the current PSW as the old PSW and loads the new PSW.
    ///
    /// - `slots`: the places of the two PSWs.
    pub(crate) fn exchange_psw(&mut self, slots: PswSlots) -> Result<(), Trap> {
        let mut bytes = [0; 16];
        A::encode_psw(&self.psw, self.length, &mut bytes);
        let old = self.storage.write(self.prefix_place(slots.old), &bytes[..A::PSW_SIZE]);
        if old.is_err()
            || self.storage.read(self.prefix_place(slots.new), &mut bytes[..A::PSW_SIZE]).is_err()
        {
            self.stop(Exit::Unsupported("a prefix area outside main storage"));
            return Ok(());
        }
        self.storage.keys().record_access(self.prefix_place(0), A::KEY_BLOCK, true);
        self.accept_psw(A::decode_psw(&bytes))
    }

    /// Records an interruption code. It goes into the prefix area, or in BC mode
    /// into the old PSW.
    ///
    /// - `offset`: the place in the prefix area.
    /// - `code`: the interruption code.
    fn record_code(&mut self, offset: u64, code: u16) {
        self.psw.interruption_code = code;
        if A::stores_interruption_code(&self.psw) {
            self.store_in_prefix(offset, u32::from(self.length) << 16 | u32::from(code));
        }
    }

    /// Does a supervisor-call interruption.
    ///
    /// - `number`: the number in the instruction.
    pub(crate) fn supervisor_call(&mut self, number: u8) -> Result<(), Trap> {
        self.record_code(SUPERVISOR_CALL_CODE, number.into());
        self.exchange_psw(A::SUPERVISOR_CALL)
    }

    /// Does an external interruption.
    ///
    /// - `code`: the external interruption code.
    /// - `sender`: the address of the CPU, if a CPU sent the signal.
    pub(crate) fn external_interruption(&mut self, code: u16, sender: Option<u16>) {
        let is_intercepted = self.host.as_ref().is_some_and(|host| host.intercepts_external());
        if !is_intercepted {
            self.abort_between_instructions(Abort::EXTERNAL);
        }
        self.psw.interruption_code = code;
        if A::stores_interruption_code(&self.psw) {
            self.store_in_prefix(EXTERNAL_CODE, code);
        }
        // In BC mode, the field changes only if there is a sender.
        if sender.is_some() || A::stores_interruption_code(&self.psw) {
            self.store_in_prefix(EXTERNAL_SENDER, sender.unwrap_or(0));
        }
        if is_intercepted {
            self.leave_virtual_machine(Leave::External);
            return;
        }
        if let Err(trap) = self.exchange_psw(A::EXTERNAL) {
            self.program_interruption(trap);
        }
    }

    /// Stores the data that identify the operand of an access exception.
    ///
    /// - `code`: the program interruption code.
    fn store_translation_data(&mut self, code: ProgramCode) {
        let is_protection = code == ProgramCode::PROTECTION && A::HAS_SUPPRESSION_ON_PROTECTION;
        if is_protection || code.has_access_identification() {
            self.store_in_prefix(ACCESS_IDENTIFICATION, self.access_identification);
            self.store_in_prefix(OPERAND_IDENTIFICATION, self.operand_identification);
            self.operand_identification = 0;
        }
        let address = self.translation_address;
        let is_long = A::PSW_SIZE == 16;
        if is_long && (is_protection || code.has_translation_address()) {
            self.store_in_prefix(A::TRANSLATION_ADDRESS, address);
        } else if is_protection || code.has_translation_address() || code.has_space_number() {
            // A field of 32 bits is the low half of the 64-bit field.
            let offset = A::TRANSLATION_ADDRESS + if is_long { 4 } else { 0 };
            self.store_in_prefix(offset, address as u32);
        }
    }

    /// Does a program interruption.
    ///
    /// - `trap`: the reason for the interruption. It has code 0 if there is only a program
    ///   event.
    pub(crate) fn program_interruption(&mut self, mut trap: Trap) {
        if trap.code == ProgramCode::LEAVE {
            self.complete_leave();
            return;
        }
        let event = self.event_flag(trap.code);
        let is_intercepted = self.intercepts_program(trap, event);
        let mut flags = event;
        self.execute_target = None;
        let length = self.length;
        let failed = Psw {
            address: self.psw.address.wrapping_sub(length.into()) & self.psw.address_mask,
            ..self.psw
        };
        if self.transaction.is_active() {
            // The old PSW then points to the start of the transaction.
            let Some(unfiltered) = self.abort_by_exception(trap, event) else {
                if let Some(host) = &self.host {
                    host.set_intercepting(false);
                }
                return;
            };
            trap = unfiltered;
            flags |= TRANSACTION_EVENT;
        } else {
            if trap.code.has_data_code() && self.has_all_float_registers() {
                self.float_control.set_data_exception(trap.data);
            }
            if trap.code.nullifies() {
                self.psw.address = failed.address;
            }
        }
        let code = trap.code.0 | flags;
        self.record_code(PROGRAM_CODE, code);
        if A::stores_interruption_code(&self.psw) {
            self.store_translation_data(trap.code);
            if trap.code.has_data_code() {
                self.store_in_prefix(DATA_EXCEPTION_CODE, u32::from(trap.data));
            }
            if let Some(offset) = A::BREAKING_EVENT {
                self.store_in_prefix(offset, self.breaking_event);
            }
            if event != 0 {
                self.store_events();
            }
        }
        self.observer.event(Event::ProgramInterruption { code, length, address: self.psw.address });
        if is_intercepted {
            let is_operation = trap.code == ProgramCode::OPERATION;
            self.leave_virtual_machine(Leave::Program { is_operation });
            return;
        }

        let loaded = self.exchange_psw(A::PROGRAM);
        // If the new PSW points to the instruction that failed, and nothing else
        // changed, the interruption occurs again and again. The same is true if
        // the new PSW is not valid. A virtual machine is different: its host can stop it.
        if self.host.is_some() {
            if loaded.is_err() {
                self.program_interruption(ProgramCode::SPECIFICATION.into());
            }
        } else if loaded.is_err() || is_same_state(&failed, &self.psw) {
            self.stop(Exit::ProgramLoop);
        }
    }
}

/// Returns true if two PSWs are equal, without the condition code and the
/// interruption code.
///
/// - `a`, `b`: the PSWs.
fn is_same_state(a: &Psw, b: &Psw) -> bool {
    Psw { condition: 0, interruption_code: 0, ..*a }
        == Psw { condition: 0, interruption_code: 0, ..*b }
}
