// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// IPL.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from cpu.c and ipl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The state of one CPU, and the loop that executes instructions.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hh_processor::signals::{Port, SignalGroup};
use hh_processor::system::System;
use hh_processor::{CapturedState, Clock, CpuState, Exit, IgnoreEvents, Observer, Processor};
use hh_storage::{CpuGroup, MainStorage, Member};

use crate::arch::{Arch, Cr0};
use crate::float::FloatControl;
use crate::format::{Address, Instruction, Register};
use crate::instruction_set::InstructionSet;
use crate::interpretive::{Guests, Host};
use crate::operand::{Operand, Word};
use crate::operation::Outcome;
use crate::program::{ProgramCode, Trap};
use crate::program_event::EventRecorder;
use crate::psw::{AddressMode, Psw};
use crate::space::{Location, Space};
use crate::timer::Timers;
use crate::transaction::{Abort, Transaction};
use crate::translation::{AccessBuffer, AccessListBuffer, LookasideBuffer};
use crate::vector::Vector;

/// The number of instructions after which the CPU examines its timers.
pub(crate) const POLL_INTERVAL: u64 = 1024;

/// One guest CPU that uses the interpreter.
///
/// Instruction handlers use the methods of this type to read and change
/// registers, storage and the PSW.
pub struct Cpu<A: Arch> {
    /// The general registers. An architecture with 32-bit registers uses the low
    /// half of each element.
    pub(crate) general: [u64; 16],
    /// The control registers, in the same form.
    pub(crate) control: [u64; 16],
    /// The access registers.
    pub(crate) access: [u32; 16],
    /// The vector registers. The left half of each of the first 16 registers is also a
    /// floating-point register.
    pub(crate) vector: [Vector; 32],
    /// The floating-point-control register.
    pub float_control: FloatControl,
    /// The program status word. A handler can change the condition code and the
    /// program mask here. Only an interruption or an instruction such as `LPSWE`
    /// replaces the PSW.
    pub psw: Psw,
    /// The length of the last instruction, in bytes. For the target of an
    /// execute instruction, this is the length of the execute instruction.
    pub(crate) length: u8,
    /// The address of the instruction that an execute instruction now executes.
    pub(crate) execute_target: Option<u64>,
    /// The last instruction that an execute instruction executed, after its modification.
    pub(crate) executed: Instruction,
    /// The address of the last instruction that did not continue in sequence.
    pub(crate) breaking_event: u64,
    /// The TOD programmable field. It is a part of each value that `STCKE` stores.
    pub(crate) programmable_field: u16,
    /// The z/Architecture state of a CPU that is in ESA/390.
    pub(crate) captured: CapturedState,
    /// The absolute address of the prefix area.
    pub(crate) prefix: u64,
    /// The address and the address space of the last access that caused an exception.
    pub(crate) translation_address: u64,
    /// The access register of the last access that caused an exception.
    pub(crate) access_identification: u8,
    /// The current transaction.
    pub(crate) transaction: Transaction,
    /// The program events that the control program wants, and those that occurred.
    pub(crate) events: Box<EventRecorder>,
    /// The CPU must examine each storage access, for the transaction or for the events.
    pub(crate) checks_accesses: bool,
    /// The registers of `MVPG`, if it caused the last access exception.
    pub(crate) operand_identification: u8,
    /// The saved results of address translation.
    pub(crate) lookaside: LookasideBuffer,
    /// The saved results of the storage checks.
    pub(crate) accesses: AccessBuffer<A>,
    /// The saved results of access-register translation.
    pub(crate) access_list: AccessListBuffer,
    /// Receives the requests of other CPUs.
    pub(crate) member: Member,
    /// Receives the signals of other CPUs, and sends signals.
    pub(crate) port: Port,
    /// The reason why the CPU cannot execute instructions.
    pub(crate) halt: Option<Exit>,
    /// The run loop must examine the CPU state before the next instruction. Set
    /// this after a change that can stop the CPU or permit an interruption.
    pub(crate) attention: bool,
    pub(crate) count: u64,
    pub(crate) timers: Timers,
    pub(crate) clock: Arc<Clock>,
    pub(crate) system: Arc<System>,
    pub(crate) storage: Arc<MainStorage>,
    /// An absolute address below this number is also the place of the byte in main storage.
    /// This is the size of main storage, but it is zero for the CPU of most virtual machines.
    pub(crate) limit: u64,
    /// The host of the virtual machine, if the CPU is in one.
    pub(crate) host: Option<Box<Host>>,
    /// The CPUs of virtual machines that this CPU executed.
    pub(crate) guests: Option<Box<Guests<A>>>,
    /// The time of the virtual machine minus the time of the clock.
    pub(crate) epoch: u64,
    /// The bits of control register 0 that can have an effect. The host of a virtual machine
    /// can prevent the use of registers.
    pub(crate) permitted_controls: u64,
    instructions: Arc<InstructionSet<A>>,
    pub(crate) observer: Box<dyn Observer>,
}

impl<A: Arch> Cpu<A> {
    /// Makes a CPU and does an initial reset.
    ///
    /// - `storage`: the main storage that all CPUs share.
    /// - `clock`: the time-of-day clock that all CPUs share.
    /// - `instructions`: the instructions of the features that are on.
    pub fn new(
        storage: Arc<MainStorage>,
        clock: Arc<Clock>,
        instructions: Arc<InstructionSet<A>>,
    ) -> Self {
        let system = Arc::new(System::new(Arc::clone(&storage), A::CHANNELS));
        let mut cpu = Self {
            limit: storage.size(),
            host: None,
            guests: None,
            epoch: 0,
            permitted_controls: u64::MAX,
            executed: Instruction(0),
            general: [0; 16],
            control: [0; 16],
            access: [0; 16],
            vector: [Vector::default(); 32],
            float_control: FloatControl::default(),
            psw: Psw::zero(),
            length: 0,
            execute_target: None,
            breaking_event: 1,
            programmable_field: 0,
            captured: CapturedState::default(),
            prefix: 0,
            translation_address: 0,
            access_identification: 0,
            operand_identification: 0,
            transaction: Transaction::default(),
            events: Box::default(),
            checks_accesses: false,
            lookaside: LookasideBuffer::new(Self::BLOCK_SIZE),
            accesses: AccessBuffer::new(),
            access_list: AccessListBuffer::default(),
            member: CpuGroup::join(storage.cpus()),
            halt: None,
            attention: true,
            count: 0,
            timers: Timers::default(),
            clock,
            port: SignalGroup::join(&system.signals, 0),
            system,
            storage,
            instructions,
            observer: Box::new(IgnoreEvents),
        };
        cpu.initial_reset();
        cpu
    }

    /// Returns the instructions of the features that are on.
    pub fn instructions(&self) -> &InstructionSet<A> {
        &self.instructions
    }

    /// Returns the instructions of the features that are on, for a run loop.
    pub(crate) fn shared_instructions(&self) -> Arc<InstructionSet<A>> {
        Arc::clone(&self.instructions)
    }

    /// Replaces the instructions, after the operator turns features on or off.
    ///
    /// - `instructions`: the new instructions.
    pub fn set_instructions(&mut self, instructions: Arc<InstructionSet<A>>) {
        self.instructions = instructions;
        // The CPUs of virtual machines have the same features.
        self.guests = None;
    }

    /// Returns the time-of-day clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Returns the time of day.
    #[inline]
    pub fn time(&self) -> u64 {
        self.clock.now().wrapping_add(self.epoch)
    }

    /// Returns the time of day as a value that is different from all earlier results.
    pub fn unique_time(&self) -> u64 {
        self.clock.unique().wrapping_add(self.epoch)
    }

    /// Examines the timers again before the next instruction, for example because
    /// a program changed the clock.
    pub fn examine_timers(&mut self) {
        self.attention = true;
    }

    /// Returns the address of the CPU.
    pub fn cpu_address(&self) -> u16 {
        self.port.address()
    }

    /// Returns the data that all CPUs of the machine share.
    pub fn system(&self) -> &System {
        &self.system
    }

    /// Returns main storage.
    pub fn storage(&self) -> &MainStorage {
        &self.storage
    }

    /// Reads the low part of a general register.
    ///
    /// - `M`: the type that the instruction reads.
    /// - `register`: the register.
    #[inline(always)]
    pub fn register<M: Operand>(&self, register: Register) -> M {
        M::from_register(self.general[register.index()])
    }

    /// Writes the low part of a general register. The other part does not change.
    ///
    /// - `register`: the register.
    /// - `value`: the new value.
    #[inline(always)]
    pub fn set_register<W: Word>(&mut self, register: Register, value: W) {
        let whole = &mut self.general[register.index()];
        *whole = value.into_register(*whole);
    }

    /// Reads the low halves of two registers as one number.
    ///
    /// - `register`: the register with the high part. The low part is in the next
    ///   register.
    #[inline(always)]
    pub fn pair(&self, register: Register) -> u64 {
        u64::from(self.register::<u32>(register)) << 32
            | self.register::<u32>(register.next()) as u64
    }

    /// Writes one number to the low halves of two registers.
    ///
    /// - `register`: the register for the high part. The low part goes to the next
    ///   register.
    /// - `value`: the number.
    #[inline(always)]
    pub fn set_pair(&mut self, register: Register, value: u64) {
        self.set_register(register, (value >> 32) as u32);
        self.set_register(register.next(), value as u32);
    }

    /// Reads two 64-bit registers as one number.
    ///
    /// - `register`: the register with the high part. The low part is in the next
    ///   register.
    pub fn quadword_register(&self, register: Register) -> u128 {
        u128::from(self.register::<u64>(register)) << 64
            | u128::from(self.register::<u64>(register.next()))
    }

    /// Writes one number to two 64-bit registers.
    ///
    /// - `register`: the register for the high part. The low part goes to the next
    ///   register.
    /// - `value`: the number.
    pub fn set_quadword_register(&mut self, register: Register, value: u128) {
        self.set_register(register, (value >> 64) as u64);
        self.set_register(register.next(), value as u64);
    }

    /// Reads the low part of a control register.
    ///
    /// - `W`: the part that the instruction reads.
    /// - `register`: the register.
    pub fn control_register<W: Word>(&self, register: Register) -> W {
        W::from_register(self.control[register.index()])
    }

    /// Writes the low part of a control register. The other part does not change.
    ///
    /// - `register`: the register.
    /// - `value`: the new value.
    pub fn set_control_register<W: Word>(&mut self, register: Register, value: W) {
        let whole = &mut self.control[register.index()];
        let old = *whole;
        *whole = value.into_register(old);
        let new = *whole;
        if register.index() == 0 && (new ^ old) & Cr0::TRANSLATION_FORMAT != 0 {
            self.purge_lookaside();
        }
        if new != old && matches!(register.index(), 0 | 1 | 7 | 13) {
            self.forget_accesses();
        }
        // The register can contain interruption masks.
        self.attention = true;
    }

    /// Reads an access register.
    ///
    /// - `register`: the register.
    pub fn access_register(&self, register: Register) -> u32 {
        self.access[register.index()]
    }

    /// Writes an access register.
    ///
    /// - `register`: the register.
    /// - `value`: the new value.
    pub fn set_access_register(&mut self, register: Register, value: u32) {
        self.access[register.index()] = value;
    }

    /// Reads a general register that contains an address.
    ///
    /// - `register`: the register.
    #[inline(always)]
    pub fn address_register(&self, register: Register) -> u64 {
        self.wrap(self.general[register.index()])
    }

    /// Removes the address bits that the address mode does not use. Thus the
    /// address zero comes after the last address.
    ///
    /// - `address`: the address.
    #[inline(always)]
    pub fn wrap(&self, address: u64) -> u64 {
        address & self.psw.address_mask
    }

    /// Writes an address to a general register. In the 24-bit and 31-bit address
    /// modes, the high half of the register does not change.
    ///
    /// - `register`: the register.
    /// - `address`: the address.
    #[inline(always)]
    pub fn set_address_register(&mut self, register: Register, address: u64) {
        if self.psw.extended {
            self.set_register(register, address);
        } else {
            self.set_register(register, address as u32);
        }
    }

    /// Writes the address of a byte that an instruction found to a general register. In
    /// the 24-bit address mode, the first byte of the register does not change. In the
    /// 64-bit address mode, the address replaces all bits.
    ///
    /// - `register`: the register.
    /// - `address`: the address.
    /// - `keep_mode_bit`: true if the instruction does not change the first bit of the
    ///   32-bit register in the 31-bit address mode.
    pub fn insert_address(&mut self, register: Register, address: u64, keep_mode_bit: bool) {
        let kept = match self.psw.mode() {
            AddressMode::Bits24 => 0xFF00_0000,
            AddressMode::Bits31 if keep_mode_bit => 0x8000_0000,
            _ => 0,
        };
        let high = self.register::<u64>(register) & kept;
        self.set_address_register(register, high | address);
    }

    /// Writes the result of an operation that changes a register: sets the condition
    /// code, and causes an interruption for an overflow if the program mask permits.
    /// The handler writes the register first.
    ///
    /// - `outcome`: the result of the operation.
    #[inline(always)]
    pub fn complete<W>(&mut self, outcome: Outcome<W>) -> Result<(), Trap> {
        self.psw.condition = outcome.condition;
        self.trap_if(outcome.overflow, Psw::FIXED_POINT_OVERFLOW, ProgramCode::FIXED_POINT_OVERFLOW)
    }

    /// Causes an interruption for an exception that the program mask can ignore.
    ///
    /// - `exception`: true if the exception occurred.
    /// - `mask`: the bit of the program mask that permits the interruption.
    /// - `code`: the program interruption code.
    #[inline(always)]
    pub fn trap_if(&self, exception: bool, mask: u8, code: ProgramCode) -> Result<(), Trap> {
        if exception && self.psw.program_mask & mask != 0 { Err(code.into()) } else { Ok(()) }
    }

    /// Calculates an operand address.
    ///
    /// - `operand`: the base, the index and the displacement.
    #[inline(always)]
    pub fn address(&self, operand: Address) -> u64 {
        let part = |register: Register| match register.index() {
            0 => 0,
            index => self.general[index],
        };
        part(operand.base)
            .wrapping_add(part(operand.index))
            .wrapping_add(operand.displacement as u64)
            & self.psw.address_mask
    }

    /// Calculates the place of a storage operand.
    ///
    /// - `operand`: the base, the index and the displacement.
    #[inline(always)]
    pub fn operand(&self, operand: Address) -> Location {
        Space::from(operand.base).at(self.address(operand))
    }

    /// Returns the place of a storage operand that has its address in a register.
    ///
    /// - `register`: the register.
    #[inline(always)]
    pub fn register_operand(&self, register: Register) -> Location {
        Space::from(register).at(self.address_register(register))
    }

    /// Returns the place of a storage operand that has an address relative to the current
    /// instruction. It is in the address space of the instructions.
    ///
    /// - `halfwords`: the distance from the start of the current instruction.
    #[inline(always)]
    pub fn relative_operand(&self, halfwords: i32) -> Location {
        Space::INSTRUCTION.at(self.relative_address(halfwords))
    }

    /// Returns the place that is a number of bytes after a different place. Address zero
    /// comes after the last address.
    ///
    /// - `location`: the place.
    /// - `distance`: the number of bytes. A negative number, as `u64`, goes back.
    #[inline(always)]
    pub fn after(&self, location: Location, distance: u64) -> Location {
        location.space.at(self.wrap(location.address.wrapping_add(distance)))
    }

    /// Returns the prefix register.
    pub fn prefix(&self) -> u64 {
        self.prefix
    }

    /// Returns the address of the current instruction. If it is the target of an
    /// execute instruction, this is the address of the target.
    #[inline(always)]
    pub fn instruction_address(&self) -> u64 {
        self.execute_target.unwrap_or_else(|| self.sequential_address())
    }

    /// Causes an exception if the instruction is the target of an execute instruction.
    pub fn require_no_execute(&self) -> Result<(), Trap> {
        if self.execute_target.is_some() { Err(ProgramCode::EXECUTE.into()) } else { Ok(()) }
    }

    /// Returns the address of the last instruction that came from the normal
    /// sequence. This can be an execute instruction.
    #[inline(always)]
    fn sequential_address(&self) -> u64 {
        self.psw.address.wrapping_sub(self.length.into()) & self.psw.address_mask
    }

    /// Records that the current instruction branches.
    #[inline(always)]
    pub(crate) fn note_branch(&mut self) {
        self.breaking_event = self.sequential_address();
        self.events.has_branched = true;
    }

    /// Continues at a different instruction.
    ///
    /// - `address`: the address of the instruction.
    #[inline(always)]
    pub fn branch(&mut self, address: u64) {
        self.note_branch();
        self.psw.address = address & self.psw.address_mask;
    }

    /// Continues at an address relative to the current instruction.
    ///
    /// - `halfwords`: the distance from the start of the current instruction.
    #[inline(always)]
    pub fn branch_relative(&mut self, halfwords: i32) {
        self.branch(self.relative_address(halfwords));
    }

    /// Changes the address mode, and continues at a different instruction.
    ///
    /// - `address`: the address of the instruction. In z/Architecture, the low bit
    ///   selects the 64-bit mode. Otherwise, the high bit of the low word selects
    ///   the 31-bit mode. S/370 has only the 24-bit mode.
    pub fn branch_and_set_mode(&mut self, address: u64) {
        let mut next = self.psw;
        next.set_target::<A>(address);
        self.branch_to(next);
    }

    /// Continues at a different instruction with a PSW that the handler prepared. The PSW
    /// must be valid, and have the same system mask and the same wait state.
    ///
    /// - `next`: the PSW after the branch.
    #[inline(always)]
    pub(crate) fn branch_to(&mut self, next: Psw) {
        self.note_branch();
        self.psw = next;
    }

    /// Changes the address mode, and continues at a different instruction. This function
    /// cannot start or stop the 64-bit mode.
    ///
    /// - `address`: the address of the instruction. In the 64-bit mode, all its bits are the
    ///   address. Otherwise, the high bit of the low word selects the 31-bit mode.
    pub fn branch_in_mode(&mut self, address: u64) {
        self.branch_to(self.psw_in_mode(address));
    }

    /// Returns the PSW after [`Cpu::branch_in_mode`].
    ///
    /// - `address`: the address of the instruction.
    pub(crate) fn psw_in_mode(&self, address: u64) -> Psw {
        let mut next = self.psw;
        if !next.extended {
            let is_31_bit = A::HAS_31_BIT_MODE && address & 0x8000_0000 != 0;
            next.set_mode(if is_31_bit { AddressMode::Bits31 } else { AddressMode::Bits24 });
        }
        next.address = address & next.address_mask;
        next
    }

    /// Returns the address of the next instruction, with bits that tell the address mode.
    /// [`Cpu::branch_and_set_mode`] can use the result.
    pub fn return_address(&self) -> u64 {
        self.psw.address
            | match self.psw.mode() {
                AddressMode::Bits64 => 1,
                AddressMode::Bits31 => 0x8000_0000,
                AddressMode::Bits24 => 0,
            }
    }

    /// Causes the CPU to execute the current instruction again. A long instruction
    /// uses this after each part, so that an interruption can occur between the
    /// parts. The registers then contain the position in the operands.
    pub fn repeat_instruction(&mut self) {
        self.psw.address = self.sequential_address();
    }

    /// Calculates an address relative to the current instruction.
    ///
    /// - `halfwords`: the distance from the start of the current instruction.
    #[inline(always)]
    pub fn relative_address(&self, halfwords: i32) -> u64 {
        let distance = i64::from(halfwords) * 2;
        self.instruction_address().wrapping_add_signed(distance) & self.psw.address_mask
    }

    /// Does an action with a different PSW, and then restores the PSW. Use it to access an
    /// operand with a different access key or address mode.
    ///
    /// - `change`: changes the PSW.
    /// - `action`: the action. It must not change the PSW.
    #[inline(always)]
    pub fn with_psw<T>(
        &mut self,
        change: impl FnOnce(&mut Psw),
        action: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let psw = self.psw;
        change(&mut self.psw);
        let result = action(self);
        self.psw = psw;
        result
    }

    /// Causes an exception if the CPU is in the problem state.
    #[inline(always)]
    pub fn require_supervisor(&self) -> Result<(), Trap> {
        if self.psw.has_state(Psw::PROBLEM) {
            return Err(ProgramCode::PRIVILEGED_OPERATION.into());
        }
        Ok(())
    }

    /// Causes an exception if the program is not permitted to use an access key.
    ///
    /// - `key`: the access key, in the high four bits.
    pub fn require_key(&self, key: u8) -> Result<(), Trap> {
        // Control register 3 has a mask with one bit for each key.
        if self.control[3] << (key >> 4) & 0x8000_0000 != 0 {
            return Ok(());
        }
        self.require_supervisor()
    }

    /// Causes an exception if an address or a register number is not a multiple
    /// of the alignment.
    ///
    /// - `value`: the address or the register number.
    /// - `alignment`: a power of two.
    #[inline(always)]
    pub fn require_alignment(&self, value: u64, alignment: u64) -> Result<(), Trap> {
        if value & (alignment - 1) != 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        Ok(())
    }

    /// Causes an exception if the number of a register is odd. An instruction that
    /// uses a pair of registers must name the first one, which is even.
    ///
    /// - `register`: the register.
    #[inline(always)]
    pub fn require_even(&self, register: Register) -> Result<(), Trap> {
        self.require_alignment(register.number().into(), 2)
    }

    /// Executes the instruction at an address, for an execute instruction.
    ///
    /// - `target`: the address of the instruction.
    /// - `modifier`: the function adds the one bits of this byte to byte 1.
    pub fn execute_at(&mut self, target: u64, modifier: u8) -> Result<(), Trap> {
        let needs_checks = self.needs_checks();
        let fetched = if needs_checks {
            self.fetch_with_checks(target)?
        } else {
            self.fetch_instruction(target)?
        };
        let instruction = Instruction(fetched.0 | u64::from(modifier) << 48);
        // EXECUTE and EXECUTE RELATIVE LONG cannot be the target.
        let first = instruction.byte(0);
        if first == 0x44 || first == 0xC6 && instruction.byte(1) & 15 == 0 {
            return Err(ProgramCode::EXECUTE.into());
        }
        if needs_checks {
            self.examine_instruction(target, instruction)?;
        }
        self.count += 1;
        self.execute_target = Some(target);
        self.executed = instruction;
        let execute = self.instructions.find(instruction);
        let result = execute(self, instruction);
        self.execute_target = None;
        result
    }

    /// Fetches and executes the next instruction.
    ///
    /// - `instructions`: the same set as in `self`. The run loop holds it, so
    ///   that the function does not read the pointer for each instruction.
    #[inline(always)]
    pub(crate) fn step(&mut self, instructions: &InstructionSet<A>) {
        self.count += 1;
        let result = match self.fetch_halfwords(self.psw.address) {
            // The host processor predicts the branch to one of these calls. Thus it knows the
            // address of the next instruction before it has the bytes of this one. A loop
            // of simple instructions then needs 30% less time.
            Ok(bytes) => match Instruction::length_of((bytes >> 56) as u8) {
                2 => self.advance_and_execute::<2>(instructions, bytes),
                4 => self.advance_and_execute::<4>(instructions, bytes),
                _ => self.advance_and_execute::<6>(instructions, bytes),
            },
            Err(trap) => {
                // The length is not known. The architecture permits any length.
                self.advance(2);
                Err(trap)
            }
        };
        if let Err(trap) = result {
            self.program_interruption(trap);
        }
    }

    /// Moves the PSW to the next instruction, and executes the current instruction.
    ///
    /// - `LENGTH`: the length of the current instruction, in bytes.
    /// - `instructions`: see [`Cpu::step`].
    /// - `bytes`: see [`Instruction::from_bytes`].
    #[inline(always)]
    fn advance_and_execute<const LENGTH: u8>(
        &mut self,
        instructions: &InstructionSet<A>,
        bytes: u64,
    ) -> Result<(), Trap> {
        self.advance(LENGTH);
        let instruction = Instruction::from_bytes(bytes, LENGTH);
        // The PSW already points to the next instruction. Thus a handler writes the address
        // only for a branch.
        instructions.find(instruction)(self, instruction)
    }

    /// Prepares the CPU for the next call of [`Cpu::run_interval`].
    pub(crate) fn start_interval(&mut self) {
        self.attention = false;
        self.accesses.purge_code();
    }

    /// Runs instructions until the CPU must examine its state. It returns the number of
    /// instructions.
    ///
    /// - `maximum`: the maximum number of instructions, 1 or more.
    /// - `step`: executes one instruction.
    #[inline(always)]
    pub(crate) fn run_interval(&mut self, maximum: u64, step: impl Fn(&mut Self)) -> u64 {
        for number in 1..=maximum {
            step(self);
            if self.attention {
                return number;
            }
        }
        maximum
    }

    /// Runs instructions until the budget ends or the CPU cannot continue.
    ///
    /// - `budget`: the maximum number of instructions.
    fn run_active(&mut self, budget: u64) -> Exit {
        let instructions = Arc::clone(&self.instructions);
        let mut remaining = budget;
        while remaining > 0 {
            if self.member.has_request() {
                self.purge_after_request();
                // The transaction contains results of the translation tables before the
                // change.
                self.abort_between_instructions(Abort::OTHER);
            }
            if self.port.has_order() {
                self.perform_order();
            }
            self.publish_activity();
            // Examine the state at the start, after an instruction that changed it,
            // and after each interval.
            self.start_interval();
            self.select_events();
            if let Some(exit) = self.halt.filter(|exit| !matches!(exit, Exit::Wait { .. })) {
                return exit;
            }
            if self.take_machine_check() || self.take_external() || self.take_input_output() {
                // The new PSW can also be a wait state, or permit an interruption.
                remaining -= 1;
                continue;
            }
            if let Some(wait) = self.halt {
                return wait;
            }
            let interval = remaining.min(POLL_INTERVAL);
            remaining -= if self.needs_checks() {
                self.run_interval(interval, |cpu| cpu.step_with_checks(&instructions))
            } else {
                self.run_interval(interval, |cpu| cpu.step(&instructions))
            };
        }
        self.halt.unwrap_or(Exit::Budget)
    }

    /// Moves the PSW to the next instruction.
    ///
    /// - `length`: the length of the current instruction, in bytes.
    #[inline(always)]
    pub(crate) fn advance(&mut self, length: u8) {
        self.length = length;
        self.psw.address = self.psw.address.wrapping_add(length.into()) & self.psw.address_mask;
    }
}

impl<A: Arch> Processor for Cpu<A> {
    fn architecture(&self) -> &'static str {
        A::NAME
    }

    fn reset(&mut self) {
        self.execute_target = None;
        self.reset_transaction();
        self.port.clear_interruptions();
        self.purge_after_request();
        self.enter_stopped_state();
    }

    fn initial_reset(&mut self) {
        self.reset();
        self.psw = Psw::zero();
        self.length = 0;
        self.breaking_event = 1;
        self.programmable_field = 0;
        self.captured = CapturedState::default();
        self.float_control = FloatControl::default();
        self.prefix = 0;
        self.control = [0; 16];
        self.access = [0; 16];
        self.purge_after_request();
        for &(register, value) in A::RESET_CONTROLS {
            self.control[register] = value;
        }
        self.reset_timers();
    }

    fn restart(&mut self) {
        self.halt = None;
        self.port.set_operating(true);
        self.abort_between_instructions(Abort::OTHER);
        self.psw.interruption_code = 0;
        if let Err(trap) = self.exchange_psw(A::RESTART) {
            self.program_interruption(trap);
        }
    }

    fn start(&mut self) {
        self.port.set_operating(true);
        // A PSW with the wait bit on keeps the CPU in the wait state.
        self.halt = self.halt_reason();
    }

    fn load_initial_psw(&mut self) -> bool {
        let mut bytes = [0; 16];
        if self.storage.read(self.prefix, &mut bytes[..A::PSW_SIZE]).is_err()
            || self.load_psw(A::decode_psw(&bytes)).is_err()
        {
            self.enter_stopped_state();
            return false;
        }
        self.psw.interruption_code = 0;
        self.start();
        true
    }

    fn run(&mut self, budget: u64) -> Exit {
        if self.member.enter() {
            self.purge_after_request();
            self.abort_between_instructions(Abort::OTHER);
        }
        let exit = self.run_active(budget);
        self.release_others();
        self.publish_activity();
        self.member.leave();
        exit
    }

    fn wait_time(&self) -> Option<Duration> {
        self.time_to_interruption()
    }

    fn connect(&mut self, system: &Arc<System>, address: u16) {
        self.port = SignalGroup::join(&system.signals, address);
        self.port.set_operating(self.halt != Some(Exit::Stopped));
        self.system = Arc::clone(system);
    }

    fn into_state(self: Box<Self>) -> CpuState {
        self.save()
    }

    fn set_state(&mut self, state: CpuState) {
        self.replace_state(state);
    }

    fn port(&self) -> &Port {
        &self.port
    }

    fn instruction_count(&self) -> u64 {
        self.count
    }

    fn general_register(&self, register: usize) -> u64 {
        self.general[register]
    }

    fn set_general_register(&mut self, register: usize, value: u64) {
        self.general[register] = value;
    }

    fn control_register(&self, register: usize) -> u64 {
        self.control[register]
    }

    fn change_control_register(&mut self, register: usize, value: u64) {
        let value = if A::PSW_SIZE == 16 { value } else { value & 0xFFFF_FFFF };
        self.control[register] = value;
        self.purge_after_request();
        self.attention = true;
    }

    fn access_register(&self, register: usize) -> u32 {
        self.access[register]
    }

    fn float_register(&self, register: usize) -> u64 {
        // The left half of each of the first 16 vector registers is a floating-point register.
        self.vector[register].element(0)
    }

    fn absolute_address(&self, real: u64) -> u64 {
        self.absolute(real)
    }

    fn set_prefix(&mut self, address: u64) {
        self.prefix = address & !(A::PREFIX_SIZE - 1);
        self.forget_accesses();
    }

    fn psw(&self) -> Vec<u8> {
        let mut bytes = [0; 16];
        A::encode_psw(&self.psw, self.length, &mut bytes);
        bytes[..A::PSW_SIZE].to_vec()
    }

    fn observe(&mut self, observer: Box<dyn Observer>) {
        self.observer = observer;
    }
}

impl<A: Arch> fmt::Debug for Cpu<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cpu")
            .field("architecture", &A::NAME)
            .field("psw", &self.psw)
            .field("halt", &self.halt)
            .finish_non_exhaustive()
    }
}
