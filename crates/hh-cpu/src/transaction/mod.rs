// SPDX-License-Identifier: QPL-1.0
// TRANSACT.C   (C) Copyright "Fish" (David B. Trout), 2017-2021
//              (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2021-2023
// TRANSACT.H   (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2020-2021
// Translated to Rust from transact.c and transact.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Transactions: groups of storage accesses that other CPUs see as one access.
//!
//! In a transaction, the CPU changes private copies of storage. See [`footprint`]. When the
//! outermost transaction ends, all other CPUs wait between two instructions. Then the CPU
//! examines that no data changed since it read them, and writes its changes. If an exception,
//! an interruption or a conflict occurs before that, the CPU discards the copies and
//! continues at the start of the transaction. This is an abort.
//!
//! A handler does not know that it is in a transaction. The access functions of the CPU use
//! the private copy, and the run loop examines each instruction before the handler runs. Thus
//! a CPU that has no transaction does only one test for each storage access.

mod footprint;
mod restriction;

use self::footprint::{Conflict, Footprint};
use self::restriction::Restriction;
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Instruction;
use crate::program::{ProgramCode, Trap};
use crate::program_event::Cr9;
use crate::psw::Psw;
use crate::space::{Location, Space};

/// The maximum nesting depth.
const MAX_DEPTH: usize = 15;
/// The maximum number of instructions in a constrained transaction, without `TEND`.
const MAX_INSTRUCTIONS: u32 = 32;
/// A constrained transaction must be in this number of bytes.
const MAX_LENGTH: u64 = 256;
/// After this number of aborts, all other CPUs wait during a constrained transaction. Thus
/// the transaction completes.
const MAX_ABORTS: u32 = 4;
/// The bit of the program interruption code that tells about a transaction.
pub(crate) const TRANSACTION_EVENT: u16 = 0x0200;
/// The place of the diagnostic block for a program interruption, in the prefix area.
const INTERRUPTION_BLOCK: u64 = 0x1800;
/// The number of bytes in a diagnostic block.
pub(crate) const BLOCK_SIZE: u64 = 256;
/// The bit of control register 0 that prevents the filter for program interruptions.
const FILTER_OVERRIDE: u64 = 1 << 54;
/// The bit of control register 2 that makes the random aborts for problem programs only.
const PROBLEM_STATE_ONLY: u64 = 4;
/// The bits of control register 2 that cause random aborts.
const RANDOM_ABORTS: u64 = 3;

/// The reason for an abort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Abort {
    /// The abort code in the diagnostic block.
    code: u64,
    /// The condition code after the abort.
    condition: u8,
}

impl Abort {
    /// An external interruption.
    pub(crate) const EXTERNAL: Self = Self::transient(2);
    /// A machine-check interruption.
    pub(crate) const MACHINE_CHECK: Self = Self::transient(5);
    /// An input/output interruption.
    pub(crate) const INPUT_OUTPUT: Self = Self::transient(6);
    /// The transaction uses too many pages.
    const FETCH_OVERFLOW: Self = Self::transient(7);
    /// The transaction uses too many pages.
    const STORE_OVERFLOW: Self = Self::transient(8);
    /// A different CPU or a channel changed data that the transaction read.
    const FETCH_CONFLICT: Self = Self::transient(9);
    /// A different CPU or a channel changed data that the transaction also changed.
    const STORE_CONFLICT: Self = Self::transient(10);
    /// The instruction is not permitted in the transaction.
    const RESTRICTED: Self = Self::persistent(11);
    /// A program exception that does not cause an interruption.
    const FILTERED: Self = Self::persistent(12);
    /// There are too many transactions in transactions.
    const NESTING: Self = Self::persistent(13);
    /// All other reasons.
    pub(crate) const OTHER: Self = Self::transient(255);

    /// Makes a reason that is possibly not present at the next attempt.
    ///
    /// - `code`: the abort code.
    const fn transient(code: u64) -> Self {
        Self { code, condition: 2 }
    }

    /// Makes a reason that is probably also present at the next attempt.
    ///
    /// - `code`: the abort code.
    const fn persistent(code: u64) -> Self {
        Self { code, condition: 3 }
    }

    /// Makes the reason that the program gives in `TABORT`.
    ///
    /// - `code`: the abort code, which is 256 or more. Its low bit selects the condition code.
    pub(crate) const fn program(code: u64) -> Self {
        Self { code, condition: 2 | (code & 1) as u8 }
    }

    /// Makes the reason for a program interruption.
    ///
    /// - `condition`: the condition code.
    const fn interruption(condition: u8) -> Self {
        Self { code: 4, condition }
    }
}

/// What a program permits in one level of a transaction.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Controls {
    /// The transaction can change access registers.
    pub(crate) access_registers: bool,
    /// The transaction can use floating-point and vector registers.
    pub(crate) float: bool,
    /// Selects the program exceptions that do not cause an interruption: 0 to 2.
    pub(crate) filter: u8,
}

/// The data of the instruction that starts an outermost transaction.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Start {
    /// See [`Controls`].
    pub(crate) controls: Controls,
    /// The pairs of general registers that an abort restores. Pair 0 is the high bit.
    pub(crate) save_mask: u8,
    /// The place of the diagnostic block.
    pub(crate) block: Option<Location>,
    /// The transaction follows the rules for a constrained transaction.
    pub(crate) is_constrained: bool,
}

/// The state of the transaction of one CPU.
#[derive(Debug)]
pub(crate) struct Transaction {
    /// The nesting depth. Zero means that there is no transaction.
    depth: usize,
    /// The effective controls of each level.
    levels: [Controls; MAX_DEPTH],
    /// The data of the outermost level.
    start: Start,
    /// The PSW after an abort, without the condition code.
    abort_psw: Psw,
    /// The general registers at the start.
    saved: [u64; 16],
    /// The number of instructions since the start.
    instructions: u32,
    /// Causes an abort before the instruction with this number.
    random_abort: Option<u32>,
    /// The storage that the transaction accessed.
    footprint: Footprint,
    /// The absolute addresses and the values that `NTSTG` stored. An abort keeps them.
    kept_stores: Vec<(u64, u64)>,
    /// The reason for an abort that an access found. See [`Transaction::request`].
    request: Option<Abort>,
    /// The logical address of the line that caused the last conflict.
    conflict_address: u64,
    /// The exception occurred when the CPU fetched an instruction.
    is_fetch_exception: bool,
    /// The number of consecutive aborts.
    aborts: u32,
}

impl Default for Transaction {
    fn default() -> Self {
        Self {
            depth: 0,
            levels: [Controls::default(); MAX_DEPTH],
            start: Start {
                controls: Controls::default(),
                save_mask: 0,
                block: None,
                is_constrained: false,
            },
            abort_psw: Psw::zero(),
            saved: [0; 16],
            instructions: 0,
            random_abort: None,
            footprint: Footprint::default(),
            kept_stores: Vec::new(),
            request: None,
            conflict_address: 0,
            is_fetch_exception: false,
            aborts: 0,
        }
    }
}

impl Transaction {
    /// Returns true if the CPU is in a transaction.
    #[inline(always)]
    pub(crate) fn is_active(&self) -> bool {
        self.depth != 0
    }

    /// Returns the nesting depth.
    pub(crate) fn depth(&self) -> u32 {
        self.depth as u32
    }

    /// Returns the effective controls of the innermost level.
    fn controls(&self) -> Controls {
        self.levels[self.depth - 1]
    }

    /// Adds a level.
    ///
    /// - `controls`: the effective controls.
    fn push(&mut self, controls: Controls) {
        self.levels[self.depth] = controls;
        self.depth += 1;
    }

    /// Requests an abort. The result stops the handler, and then the run loop does the abort.
    ///
    /// - `abort`: the reason.
    #[cold]
    pub(crate) fn request(&mut self, abort: Abort) -> Trap {
        self.request = Some(abort);
        // No exception has this code.
        ProgramCode(0).into()
    }

    /// Records that the last exception occurred when the CPU fetched an instruction.
    #[cold]
    pub(crate) fn note_fetch_exception(&mut self) {
        self.is_fetch_exception = true;
    }
}

/// Returns the class of an exception: 1, 2 or 3. The filter of the program can apply only to
/// the classes 2 and 3.
///
/// - `trap`: the exception.
/// - `is_fetch`: true if it occurred when the CPU fetched an instruction.
fn exception_class(trap: Trap, is_fetch: bool) -> u8 {
    match trap.code.0 {
        // Access exceptions.
        0x04 | 0x05 | 0x10 | 0x11 | 0x38..=0x3B if !is_fetch => 2,
        // Exceptions of access-register translation.
        0x28..=0x2D => 2,
        // The control program did not permit floating-point or vector instructions.
        0x07 if matches!(trap.data, 1..=3 | 0xFE) => 1,
        0x06..=0x0F | 0x1B | 0x1D => 3,
        _ => 1,
    }
}

/// Returns the condition code for an exception that causes an interruption.
///
/// - `code`: the program interruption code.
fn exception_condition(code: ProgramCode) -> u8 {
    match code {
        ProgramCode::OPERATION
        | ProgramCode::PRIVILEGED_OPERATION
        | ProgramCode::EXECUTE
        | ProgramCode::TRANSLATION_SPECIFICATION
        | ProgramCode::SPECIAL_OPERATION
        | ProgramCode::TRANSACTION_CONSTRAINT => 3,
        _ => 2,
    }
}

impl<A: Arch> Cpu<A> {
    /// Starts a transaction, or adds a level to the current one.
    ///
    /// - `start`: the data of the instruction.
    pub(crate) fn begin_transaction(&mut self, start: Start) -> Result<(), Trap> {
        self.psw.condition = 0;
        if self.transaction.is_active() {
            return self.begin_level(start);
        }
        if start.is_constrained
            && self.transaction.aborts >= MAX_ABORTS
            && self.member.pause_others()
        {
            self.purge_after_request();
        }
        let random_abort = self.choose_random_abort(start.is_constrained);
        let mut abort_psw = self.psw;
        if start.is_constrained {
            abort_psw.address = self.instruction_address();
        }
        let transaction = &mut self.transaction;
        transaction.start = start;
        transaction.abort_psw = abort_psw;
        transaction.saved = self.general;
        transaction.instructions = 0;
        transaction.random_abort = random_abort;
        transaction.footprint.clear();
        transaction.kept_stores.clear();
        transaction.push(start.controls);
        self.update_access_checks();
        self.events.enter_transaction();
        // The run loop must use the rules for a transaction from the next instruction.
        self.attention = true;
        Ok(())
    }

    /// Adds a level to the transaction.
    ///
    /// - `start`: the data of the instruction.
    fn begin_level(&mut self, start: Start) -> Result<(), Trap> {
        if self.transaction.depth == MAX_DEPTH {
            return Err(self.transaction.request(Abort::NESTING));
        }
        let (outer, inner) = (self.transaction.controls(), start.controls);
        self.transaction.push(Controls {
            access_registers: outer.access_registers && inner.access_registers,
            float: outer.float && inner.float,
            filter: outer.filter.max(inner.filter),
        });
        Ok(())
    }

    /// Chooses the instruction at which a random abort occurs, if control register 2 requests
    /// one.
    ///
    /// - `is_constrained`: true for a constrained transaction.
    fn choose_random_abort(&self, is_constrained: bool) -> Option<u32> {
        let control = self.control[2];
        let request = control & RANDOM_ABORTS;
        if !matches!(request, 1 | 2)
            || control & PROBLEM_STATE_ONLY != 0 && !self.psw.has_state(Psw::PROBLEM)
        {
            return None;
        }
        let mut random = [0; 2];
        hh_crypto::fill_random(&mut random);
        // A constrained transaction must complete after some attempts.
        let is_always = request == 1 && !is_constrained;
        (is_always || random[0] & 1 != 0).then(|| u32::from(random[1]) % MAX_INSTRUCTIONS + 1)
    }

    /// Ends the innermost level of a transaction. If it is the outermost level, the changes go
    /// to main storage.
    pub(crate) fn end_transaction(&mut self) -> Result<(), Trap> {
        self.psw.condition = 0;
        if self.transaction.depth > 1 {
            self.transaction.depth -= 1;
            return Ok(());
        }
        if self.transaction.random_abort.is_some() {
            return Err(self.transaction.request(Abort::OTHER));
        }
        // If the transaction only reads storage, other CPUs do not need to wait.
        if self.transaction.footprint.has_changes()
            && !self.member.pauses_others()
            && self.member.pause_others()
        {
            self.purge_after_request();
            return Err(self.transaction.request(Abort::OTHER));
        }
        if let Some(conflict) = self.transaction.footprint.conflict(&self.storage) {
            return Err(self.request_conflict_abort(conflict));
        }
        self.transaction.footprint.commit(&self.storage);
        self.member.resume_others();
        self.transaction.depth = 0;
        self.transaction.aborts = 0;
        self.update_access_checks();
        self.events.record(Cr9::TRANSACTION_END);
        self.attention = true;
        Ok(())
    }

    /// Requests an abort because of a conflict.
    ///
    /// - `conflict`: the line that a different CPU or a channel changed.
    fn request_conflict_abort(&mut self, conflict: Conflict) -> Trap {
        self.transaction.conflict_address = conflict.address;
        self.transaction.request(match conflict.access {
            Access::Fetch => Abort::FETCH_CONFLICT,
            Access::Store => Abort::STORE_CONFLICT,
        })
    }

    /// Returns the address of an operand in the private copy of the transaction.
    ///
    /// - `at`: the logical address.
    /// - `absolute`: the absolute address.
    /// - `length`: the number of bytes. The function ignores bytes after the end of the page.
    /// - `access`: the type of access.
    #[cold]
    pub(crate) fn redirect(
        &mut self,
        at: Location,
        absolute: u64,
        length: u64,
        access: Access,
    ) -> Result<u64, Trap> {
        let footprint = &mut self.transaction.footprint;
        footprint.access(&self.storage, absolute, at.address, length, access).ok_or_else(|| {
            self.transaction.request(match access {
                Access::Fetch => Abort::FETCH_OVERFLOW,
                Access::Store => Abort::STORE_OVERFLOW,
            })
        })
    }

    /// Returns the address from which the CPU must fetch a part of an instruction.
    ///
    /// - `absolute`: the absolute address.
    pub(crate) fn transaction_view(&mut self, absolute: u64) -> u64 {
        self.transaction.footprint.view(absolute)
    }

    /// Stores a doubleword that an abort of the transaction does not remove.
    ///
    /// - `at`: the place of the operand. It must be a multiple of 8.
    /// - `value`: the doubleword.
    pub(crate) fn store_nontransactionally(
        &mut self,
        at: Location,
        value: u64,
    ) -> Result<(), Trap> {
        self.require_alignment(at.address, 8)?;
        if self.transaction.is_active() {
            let absolute = self.translate(at, Access::Store)?;
            self.transaction.kept_stores.push((absolute, value));
        }
        self.store(at, value)
    }

    /// Counts an instruction of the transaction, and does the random abort.
    pub(crate) fn examine_progress(&mut self) -> Result<(), Trap> {
        let transaction = &mut self.transaction;
        if !transaction.is_active() {
            return Ok(());
        }
        transaction.instructions = transaction.instructions.saturating_add(1);
        if transaction.random_abort == Some(transaction.instructions) {
            return Err(transaction.request(Abort::OTHER));
        }
        Ok(())
    }

    /// Records the program event for an instruction, and examines that the transaction can
    /// contain it.
    ///
    /// - `address`: the address of the instruction, or of the target of an execute instruction.
    /// - `instruction`: the instruction. The PSW points to the next one.
    pub(crate) fn examine_instruction(
        &mut self,
        address: u64,
        instruction: Instruction,
    ) -> Result<(), Trap> {
        self.record_fetch(address, instruction)?;
        let transaction = &self.transaction;
        if !transaction.is_active() {
            return Ok(());
        }
        let (controls, is_constrained) = (transaction.controls(), transaction.start.is_constrained);
        let is_end = instruction.halfword(0) == 0xB2F8;
        if is_constrained {
            let length = self.psw.address.wrapping_sub(transaction.abort_psw.address);
            if length > MAX_LENGTH || transaction.instructions > MAX_INSTRUCTIONS && !is_end {
                return Err(ProgramCode::TRANSACTION_CONSTRAINT.into());
            }
        }
        let is_permitted = match Restriction::of(instruction) {
            Restriction::Permitted => true,
            Restriction::NotConstrained => !is_constrained,
            Restriction::AccessRegister => controls.access_registers,
            Restriction::Float => controls.float && !is_constrained,
            Restriction::Traced(control) => !is_constrained && !self.is_tracing(control),
            Restriction::Never => false,
        };
        if is_permitted { Ok(()) } else { Err(self.restricted_instruction()) }
    }

    /// Returns the result of an instruction that the transaction cannot contain.
    pub(crate) fn restricted_instruction(&mut self) -> Trap {
        if self.transaction.start.is_constrained {
            return ProgramCode::TRANSACTION_CONSTRAINT.into();
        }
        self.transaction.request(Abort::RESTRICTED)
    }

    /// Aborts the transaction because of an exception or a program event. It returns the
    /// exception if an interruption must follow.
    ///
    /// - `trap`: the exception, or code 0 if there is only an event.
    /// - `event`: the bit of the program interruption code for a program event, or 0.
    pub(crate) fn abort_by_exception(&mut self, mut trap: Trap, event: u16) -> Option<Trap> {
        let is_fetch = std::mem::take(&mut self.transaction.is_fetch_exception);
        // The program can find wrong data if a different CPU changed a part of the data between
        // two accesses. Thus the exception is real only if there is no conflict.
        if self.transaction.request.is_none()
            && let Some(conflict) = self.transaction.footprint.conflict(&self.storage)
        {
            self.request_conflict_abort(conflict);
        }
        if trap.code == ProgramCode::MONITOR_EVENT {
            // `MC` is a restricted instruction only if it causes an interruption.
            self.transaction.request(Abort::RESTRICTED);
        }
        let interrupted = self.psw.address.wrapping_sub(self.length.into()) & self.psw.address_mask;
        let only_event = ProgramCode(0).into();
        if let Some(abort) = self.transaction.request.take() {
            if event == 0 {
                self.abort_transaction(abort, interrupted, None);
                return None;
            }
            trap = only_event;
        }

        let address = if trap.code.nullifies() { interrupted } else { self.psw.address };
        let controls = self.transaction.controls();
        if trap.code.has_data_code() && controls.float && self.has_all_float_registers() {
            self.float_control.set_data_exception(trap.data);
        }
        let mut is_filtered = !self.transaction.start.is_constrained
            && self.control[0] & FILTER_OVERRIDE == 0
            && exception_class(trap, is_fetch) + controls.filter > 3;
        if is_filtered && event != 0 {
            // The filter does not apply to the event.
            trap = only_event;
            is_filtered = false;
        }
        let abort = if is_filtered {
            Abort::FILTERED
        } else {
            let condition = if event != 0 { 3 } else { exception_condition(trap.code) };
            Abort::interruption(condition)
        };
        let code = ProgramCode(trap.code.0 | TRANSACTION_EVENT | event);
        self.abort_transaction(abort, address, Some((code, trap.data)));
        (!is_filtered).then_some(trap)
    }

    /// Aborts the transaction between two instructions. If there is no transaction, the
    /// function does nothing.
    ///
    /// - `abort`: the reason.
    pub(crate) fn abort_between_instructions(&mut self, abort: Abort) {
        if self.transaction.is_active() {
            self.abort_transaction(abort, self.psw.address, None);
        }
    }

    /// Ends the transaction without its changes, and restores the state at its start.
    ///
    /// - `abort`: the reason.
    /// - `address`: the address of the instruction that caused the abort.
    /// - `exception`: the program interruption code and the data-exception code.
    fn abort_transaction(
        &mut self,
        abort: Abort,
        address: u64,
        exception: Option<(ProgramCode, u8)>,
    ) {
        let block = self.diagnostic_block(abort, address, exception);
        self.member.resume_others();
        self.transaction.depth = 0;
        self.transaction.random_abort = None;
        self.transaction.aborts += 1;
        for &(absolute, value) in &self.transaction.kept_stores {
            self.storage.store(absolute, value).expect("the store examined the address");
        }

        self.psw = Psw { condition: abort.condition, ..self.transaction.abort_psw };
        for (register, value) in self.transaction.saved.into_iter().enumerate() {
            if self.transaction.start.save_mask << (register / 2) & 0x80 != 0 {
                self.general[register] = value;
            }
        }
        if abort.code == Abort::interruption(0).code {
            self.store_bytes_in_prefix(INTERRUPTION_BLOCK, &block);
        }
        if let Some(at) = self.transaction.start.block {
            // An exception here must not change the data about the first exception.
            let first = (self.translation_address, self.access_identification);
            // The start of the transaction examined the block for program events.
            self.checks_accesses = false;
            if self.store_bytes(at, &block).is_err() {
                self.psw.condition = 1;
            }
            (self.translation_address, self.access_identification) = first;
        }
        self.update_access_checks();
        self.attention = true;
    }

    /// Makes the data about an abort.
    ///
    /// - `abort`, `address`, `exception`: see [`Cpu::abort_transaction`].
    fn diagnostic_block(
        &self,
        abort: Abort,
        address: u64,
        exception: Option<(ProgramCode, u8)>,
    ) -> [u8; BLOCK_SIZE as usize] {
        let mut block = [0; BLOCK_SIZE as usize];
        let mut put = |offset: usize, bytes: &[u8]| {
            block[offset..][..bytes.len()].copy_from_slice(bytes);
        };
        let has_conflict = abort == Abort::FETCH_CONFLICT || abort == Abort::STORE_CONFLICT;
        let is_constrained = self.transaction.start.is_constrained;
        put(0, &[1, u8::from(has_conflict) << 7 | u8::from(is_constrained) << 6]);
        put(6, &(self.transaction.depth as u16).to_be_bytes());
        put(8, &abort.code.to_be_bytes());
        if has_conflict {
            put(16, &self.transaction.conflict_address.to_be_bytes());
        }
        put(24, &address.to_be_bytes());
        if let Some((code, data)) = exception {
            put(32, &[self.access_identification, data]);
            put(36, &(u32::from(self.length) << 16 | u32::from(code.0)).to_be_bytes());
            put(40, &self.translation_address.to_be_bytes());
            put(48, &self.breaking_event.to_be_bytes());
        }
        put(128, self.general.map(u64::to_be_bytes).as_flattened());
        block
    }

    /// Discards the transaction for a CPU reset.
    pub(crate) fn reset_transaction(&mut self) {
        self.member.resume_others();
        self.transaction.depth = 0;
        self.transaction.aborts = 0;
        self.update_access_checks();
    }

    /// Aborts the transaction if other CPUs wait for it. The caller stops the execution of
    /// instructions, and the other CPUs must be able to continue.
    pub(crate) fn release_others(&mut self) {
        if self.member.pauses_others() {
            self.abort_between_instructions(Abort::OTHER);
        }
    }

    /// Returns the address space in which the diagnostic block is.
    ///
    /// - `at`: the operand of the instruction. The access-register mode does not apply to it.
    pub(crate) fn diagnostic_space(&self, at: Location) -> Location {
        if self.psw.space == Psw::ACCESS_REGISTER_MODE { Space::PRIMARY.at(at.address) } else { at }
    }
}
