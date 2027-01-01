// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from cpu.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Program-event recording. A debugger uses it to stop after an instruction that branches, or
//! that is in an area, or that changes an area.
//!
//! The control program selects the events in the control registers 9 to 11, and a bit of the
//! PSW permits them. The run loop then uses [`Cpu::step_with_checks`], which examines each
//! instruction. Without events, the CPU does no more work than one test for each storage
//! access and one store for each branch.

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Instruction;
use crate::instruction_set::InstructionSet;
use crate::program::{ProgramCode, Trap};
use crate::psw::AddressMode;
use crate::space::{Location, Space};

/// The bit of the program interruption code that tells about an event.
pub(crate) const EVENT: u16 = 0x0080;
/// The place of the event code in the prefix area.
const EVENT_CODE: u64 = 0x96;
/// The place of the address of the instruction in the prefix area.
const EVENT_ADDRESS: u64 = 0x98;
/// The place of the number of the access register in the prefix area.
const EVENT_ACCESS: u64 = 0xA1;
/// The bit of the system mask that permits events.
const PERMIT_EVENTS: u8 = 0x40;
/// The bit of the designation of an address space that permits events for its storage.
const SPACE_EVENTS: u64 = 0x80;

/// The bits of control register 9. The first eight bits select events, and have the same
/// positions in the event code.
pub(crate) struct Cr9;

impl Cr9 {
    /// The instruction branched.
    pub(crate) const BRANCH: u32 = 0x8000_0000;
    /// The instruction is in the area.
    pub(crate) const FETCH: u32 = 0x4000_0000;
    /// The instruction stored data in the area.
    pub(crate) const STORE: u32 = 0x2000_0000;
    /// The instruction changed a general register (S/370).
    pub(crate) const REGISTER: u32 = 0x1000_0000;
    /// The instruction set the key of a block in the area (z/Architecture).
    pub(crate) const KEY: u32 = 0x1000_0000;
    /// The instruction stored data at a real address. Only with [`Cr9::STORE`].
    pub(crate) const REAL_STORE: u32 = 0x0800_0000;
    /// The instruction used a register that contains zero to address storage.
    pub(crate) const ZERO_ADDRESS: u32 = 0x0400_0000;
    /// The instruction ended a transaction.
    pub(crate) const TRANSACTION_END: u32 = 0x0200_0000;
    /// The event [`Cr9::FETCH`] occurs before the instruction, and not after it.
    pub(crate) const NULLIFY: u32 = 0x0100_0000;
    /// The event [`Cr9::BRANCH`] occurs only for a branch into the area.
    pub(crate) const BRANCH_INTO_AREA: u32 = 0x0080_0000;
    /// Most events do not occur in a transaction.
    pub(crate) const SUPPRESS: u32 = 0x0040_0000;
    /// The event [`Cr9::STORE`] occurs only for some address spaces.
    pub(crate) const STORE_IN_SPACE: u32 = 0x0020_0000;
    /// The general registers for [`Cr9::REGISTER`]. Register 0 is the high bit.
    pub(crate) const REGISTERS: u32 = 0xFFFF;

    /// The events that [`Cr9::SUPPRESS`] prevents.
    const SUPPRESSED: u32 = Self::BRANCH
        | Self::FETCH
        | Self::STORE
        | Self::REAL_STORE
        | Self::ZERO_ADDRESS
        | Self::NULLIFY;
    /// The events for which the CPU must examine each storage access.
    const ACCESSES: u32 = Self::STORE | Self::ZERO_ADDRESS;
}

/// The events that the control program selected, and the events of the current instruction.
#[derive(Debug, Default)]
pub(crate) struct EventRecorder {
    /// The valid bits of control register 9, or zero if the PSW does not permit events.
    controls: u32,
    /// The first and the last address of the area. If the first is larger than the last, the
    /// area continues at address zero.
    area: (u64, u64),
    /// The part of `controls` that applies to the current instruction.
    enabled: u32,
    /// The events of the current instruction, as bits of control register 9.
    found: u32,
    /// The CPU must examine each storage access of the current instruction.
    watches_accesses: bool,
    /// An instruction branched. The run loop makes this false before each instruction.
    pub(crate) has_branched: bool,
    /// The address of the instruction, or of the execute instruction.
    address: u64,
    /// The address mode and the translation mode before the instruction, as in the event code.
    mode: u8,
    /// The general registers that contained zero before the instruction. Register 0 is the
    /// low bit.
    zero_registers: u16,
    /// The register that the instruction uses for an address when the base register is 0.
    alternative_base: Option<u8>,
    /// The address space of the operand in the event code, and the access register.
    space: (u8, u8),
    /// The general registers before the instruction, for [`Cr9::REGISTER`].
    general: [u64; 16],
}

impl EventRecorder {
    /// Returns true if the control program selected an event.
    #[inline(always)]
    pub(crate) fn is_enabled(&self) -> bool {
        self.controls != 0
    }

    /// Returns true if the CPU must examine each storage access.
    #[inline(always)]
    pub(crate) fn watches_accesses(&self) -> bool {
        self.watches_accesses
    }

    /// Returns true if the control program selected all of these events.
    ///
    /// - `events`: constants of [`Cr9`].
    fn is_on(&self, events: u32) -> bool {
        self.enabled & events == events
    }

    /// Returns true if the current instruction had one of these events.
    ///
    /// - `events`: constants of [`Cr9`].
    pub(crate) fn has_found(&self, events: u32) -> bool {
        self.found & events != 0
    }

    /// Records events, if the control program selected all of them.
    ///
    /// - `events`: constants of [`Cr9`].
    pub(crate) fn record(&mut self, events: u32) {
        if self.is_on(events) {
            self.found |= events;
        }
    }

    /// Records that the instruction set the key of a 4K block.
    ///
    /// - `address`: the address of the block.
    pub(crate) fn record_key(&mut self, address: u64) {
        if self.is_on(Cr9::KEY) && self.intersects(address & !0xFFF, 0x1000) {
            self.found |= Cr9::KEY;
        }
    }

    /// Discards the events of an instruction that starts an outermost transaction, if the
    /// control program does not want the events of transactions.
    pub(crate) fn enter_transaction(&mut self) {
        if self.controls & Cr9::SUPPRESS != 0 {
            self.found = 0;
        }
    }

    /// Returns true if an operand contains a byte of the area.
    ///
    /// - `first`: the address of the first byte.
    /// - `length`: the number of bytes, 1 or more.
    fn intersects(&self, first: u64, length: u64) -> bool {
        let last = first.saturating_add(length - 1);
        let (start, end) = self.area;
        if start <= end { first <= end && last >= start } else { first <= end || last >= start }
    }
}

/// Returns the register that an instruction uses for an address, if the number in the field
/// for the base register is zero.
///
/// - `instruction`: the instruction.
fn alternative_base(instruction: Instruction) -> Option<u8> {
    let index = instruction.byte(1) & 15;
    match instruction.byte(0) {
        // The register contains the address, and there is no base register.
        0x00..0x40 | 0xB9 => Some(0),
        // The instruction has an index register. Number 0 is no register.
        0x40..0x80 | 0xE3 | 0xE7 | 0xED if index != 0 => Some(index),
        _ => None,
    }
}

/// Returns true if the events of storage accesses occur together with an exception. This is
/// so if the instruction completes.
///
/// - `code`: the exception, or 0 for no exception.
fn completes(code: ProgramCode) -> bool {
    matches!(
        code,
        ProgramCode(0)
            | ProgramCode::SPECIFICATION
            | ProgramCode::FIXED_POINT_OVERFLOW
            | ProgramCode::DECIMAL_OVERFLOW
            | ProgramCode::EXPONENT_OVERFLOW
            | ProgramCode::EXPONENT_UNDERFLOW
            | ProgramCode::SIGNIFICANCE
            | ProgramCode::SPACE_SWITCH
            | ProgramCode::MONITOR_EVENT
    )
}

impl<A: Arch> Cpu<A> {
    /// Reads the controls for events from the control registers and the PSW. Use this after
    /// each change of them.
    pub(crate) fn select_events(&mut self) {
        // In BC mode, the bit of the PSW is for a channel.
        let is_permitted =
            self.psw.system_mask & PERMIT_EVENTS != 0 && A::stores_interruption_code(&self.psw);
        let controls = if is_permitted { self.control[9] as u32 & A::EVENT_CONTROLS } else { 0 };
        if controls == 0 && !self.events.is_enabled() {
            return;
        }
        let area = (self.control[10] & A::EVENT_ADDRESSES, self.control[11] & A::EVENT_ADDRESSES);
        *self.events = EventRecorder { controls, area, ..EventRecorder::default() };
        self.update_access_checks();
    }

    /// Calculates if the CPU must examine each storage access. Use this after each change of
    /// the reasons.
    pub(crate) fn update_access_checks(&mut self) {
        self.checks_accesses = self.transaction.is_active() || self.events.watches_accesses();
    }

    /// Returns true if the run loop must examine each instruction.
    pub(crate) fn needs_checks(&self) -> bool {
        self.transaction.is_active() || self.events.is_enabled()
    }

    /// Fetches and executes the next instruction. It applies the rules for transactions, and
    /// records events.
    ///
    /// - `instructions`: the instructions that this CPU has.
    pub(crate) fn step_with_checks(&mut self, instructions: &InstructionSet<A>) {
        self.count += 1;
        self.prepare_events();
        let result = self.examine_progress().and_then(|()| {
            let address = self.psw.address;
            let instruction = self.fetch_with_checks(address).inspect_err(|_| {
                // The length is not known. The architecture permits any length.
                self.advance(2);
            })?;
            self.advance(instruction.length());
            self.examine_instruction(address, instruction)?;
            instructions.find(instruction)(self, instruction)
        });
        let trap = result.err().unwrap_or(ProgramCode(0).into());
        if completes(trap.code) {
            self.record_results();
        }
        if result.is_err() || self.events.found != 0 {
            self.program_interruption(trap);
        }
    }

    /// Records the state before an instruction.
    fn prepare_events(&mut self) {
        let events = &mut self.events;
        if !events.is_enabled() {
            return;
        }
        events.enabled = events.controls;
        if self.transaction.is_active() && events.controls & Cr9::SUPPRESS != 0 {
            events.enabled &= !Cr9::SUPPRESSED;
        }
        events.watches_accesses = events.enabled & Cr9::ACCESSES != 0;
        events.found = 0;
        events.has_branched = false;
        events.address = self.psw.address;
        events.space = (0, 0);
        events.general = self.general;
        let (mode, address_bits) = match self.psw.mode() {
            AddressMode::Bits64 => (0xA0, u64::MAX),
            AddressMode::Bits31 => (0x20, u32::MAX.into()),
            AddressMode::Bits24 => (0, u32::MAX.into()),
        };
        events.zero_registers = (0..16).fold(0, |bits, register| {
            bits | u16::from(self.general[register] & address_bits == 0) << register
        });
        let translation = if A::translates(&self.psw) { 0x10 } else { 0 };
        events.mode = 0x40 | mode | translation | self.psw.space >> 4;
        self.update_access_checks();
    }

    /// Records the event for the place of an instruction. If the control program wants the
    /// interruption before the instruction, the function returns a trap.
    ///
    /// - `address`: the address of the instruction, or of the target of an execute instruction.
    /// - `instruction`: the instruction. The PSW points to the next one.
    pub(crate) fn record_fetch(
        &mut self,
        address: u64,
        instruction: Instruction,
    ) -> Result<(), Trap> {
        let events = &mut self.events;
        if !events.is_enabled() {
            return Ok(());
        }
        events.alternative_base = alternative_base(instruction);
        if !events.is_on(Cr9::FETCH) || !events.intersects(address, 1) {
            return Ok(());
        }
        if !events.is_on(Cr9::NULLIFY) {
            events.found |= Cr9::FETCH;
            return Ok(());
        }
        events.found = Cr9::FETCH | Cr9::NULLIFY;
        // The old PSW points to the instruction, and its length is zero.
        self.repeat_instruction();
        self.length = 0;
        Err(ProgramCode(0).into())
    }

    /// Records the events of a storage access.
    ///
    /// - `at`: the logical address.
    /// - `length`: the number of bytes. The function ignores bytes after the end of the block.
    /// - `access`: the type of access.
    pub(crate) fn record_access(&mut self, at: Location, length: u64, access: Access) {
        if at.space == Space::REAL {
            return;
        }
        let events = &self.events;
        let length = length.min(self.block_remainder(at.address));
        let is_store = access == Access::Store
            && events.is_on(Cr9::STORE)
            && events.intersects(at.address, length)
            && self.has_space_events(at.space);
        if is_store {
            self.record_operand(at.space, Cr9::STORE);
        } else if self.events.is_on(Cr9::ZERO_ADDRESS) && self.has_zero_address(at.space) {
            self.record_operand(at.space, Cr9::ZERO_ADDRESS);
        }
    }

    /// Returns true if stores into an address space can cause an event.
    ///
    /// - `space`: the address space.
    fn has_space_events(&mut self, space: Space) -> bool {
        !self.events.is_on(Cr9::STORE_IN_SPACE)
            || !A::translates(&self.psw)
            || self.designation(space).is_ok_and(|space| space.bits & SPACE_EVENTS != 0)
    }

    /// Returns true if the register that selects an address space contained zero before the
    /// instruction. This is the register that contains the address of the operand.
    ///
    /// - `space`: the address space.
    fn has_zero_address(&self, space: Space) -> bool {
        let events = &self.events;
        let register = match space.register() {
            Some((register, _)) if register.number() != 0 => Some(register.number()),
            Some(_) => events.alternative_base,
            None => None,
        };
        register.is_some_and(|register| events.zero_registers >> register & 1 != 0)
    }

    /// Records an event, and the address space in which it occurred.
    ///
    /// - `space`: the address space.
    /// - `event`: [`Cr9::STORE`], which has priority, or [`Cr9::ZERO_ADDRESS`].
    fn record_operand(&mut self, space: Space, event: u32) {
        if self.events.has_found(Cr9::STORE) {
            return;
        }
        self.events.found = self.events.found & !Cr9::ZERO_ADDRESS | event;
        self.events.space = if A::translates(&self.psw) {
            (self.space_identification(space) as u8, self.access_identification_of(space))
        } else {
            (0, 0)
        };
    }

    /// Records the events that are known only at the end of an instruction.
    fn record_results(&mut self) {
        let events = &mut self.events;
        let is_target =
            !events.is_on(Cr9::BRANCH_INTO_AREA) || events.intersects(self.psw.address, 1);
        if events.has_branched && is_target {
            events.record(Cr9::BRANCH);
        }
        if A::HAS_REGISTER_EVENTS && events.is_on(Cr9::REGISTER) {
            let selected = events.controls & Cr9::REGISTERS;
            let is_changed = |register: usize| events.general[register] != self.general[register];
            if (0..16).any(|register| selected << register & 0x8000 != 0 && is_changed(register)) {
                events.found |= Cr9::REGISTER;
            }
        }
    }

    /// Removes the events that do not occur together with an exception. It returns
    /// [`EVENT`], or zero if there is no event.
    ///
    /// - `code`: the exception, or 0 for no exception.
    pub(crate) fn event_flag(&mut self, code: ProgramCode) -> u16 {
        if !completes(code) {
            self.events.found &= Cr9::FETCH;
        }
        if self.events.found != 0 { EVENT } else { 0 }
    }

    /// Stores the data about the events of the instruction in the prefix area.
    pub(crate) fn store_events(&mut self) {
        let events = &self.events;
        let (space, register) = events.space;
        let has_space = events.has_found(Cr9::STORE | Cr9::ZERO_ADDRESS);
        let space = if has_space && !events.has_found(Cr9::REAL_STORE) { space } else { 0 };
        let mode = if A::HAS_REGISTER_EVENTS { 0 } else { events.mode };
        let code = (events.found >> 24) as u8;
        self.store_in_prefix(EVENT_CODE, u16::from_be_bytes([code, mode | space]));
        if A::PSW_SIZE == 16 {
            self.store_in_prefix(EVENT_ADDRESS, events.address);
        } else {
            self.store_in_prefix(EVENT_ADDRESS, events.address as u32);
        }
        if space == 1 {
            self.store_in_prefix(EVENT_ACCESS, register);
        }
        self.events.found = 0;
    }
}
