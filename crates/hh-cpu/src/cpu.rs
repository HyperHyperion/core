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

use hh_processor::{Exit, IgnoreEvents, Observer, Processor};
use hh_storage::MainStorage;

use crate::arch::Arch;
use crate::format::{Address, Instruction, Register};
use crate::instruction_set::InstructionSet;
use crate::operand::{Operand, Word};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;

/// One guest CPU that uses the interpreter.
///
/// Instruction handlers use the methods of this type to read and change
/// registers, storage and the PSW.
pub struct Cpu<A: Arch> {
    /// The general registers. An architecture with 32-bit registers uses the low
    /// half of each element.
    general: [u64; 16],
    /// The control registers, in the same form.
    pub(crate) control: [u64; 16],
    /// The program status word. A handler can change the condition code and the
    /// program mask here. Only an interruption or an instruction such as `LPSWE`
    /// replaces the PSW.
    pub psw: Psw,
    /// The length of the last instruction, in bytes. For the target of an
    /// execute instruction, this is the length of the execute instruction.
    pub(crate) length: u8,
    /// The address of the instruction that an execute instruction now executes.
    pub(crate) execute_target: Option<u64>,
    /// The address of the last instruction that did not continue in sequence.
    pub(crate) breaking_event: u64,
    /// The absolute address of the prefix area.
    pub(crate) prefix: u64,
    /// The address of the last access that protection did not permit.
    pub(crate) protected_address: u64,
    /// The reason why the CPU cannot execute instructions.
    pub(crate) halt: Option<Exit>,
    count: u64,
    pub(crate) storage: Arc<MainStorage>,
    instructions: Arc<InstructionSet<A>>,
    pub(crate) observer: Box<dyn Observer>,
}

impl<A: Arch> Cpu<A> {
    /// Makes a CPU and does an initial reset.
    ///
    /// - `storage`: the main storage that all CPUs share.
    /// - `instructions`: the instructions of the features that are on.
    pub fn new(storage: Arc<MainStorage>, instructions: Arc<InstructionSet<A>>) -> Self {
        let mut cpu = Self {
            general: [0; 16],
            control: [0; 16],
            psw: Psw::zero(),
            length: 0,
            execute_target: None,
            breaking_event: 1,
            prefix: 0,
            protected_address: 0,
            halt: None,
            count: 0,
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

    /// Replaces the instructions, after the operator turns features on or off.
    ///
    /// - `instructions`: the new instructions.
    pub fn set_instructions(&mut self, instructions: Arc<InstructionSet<A>>) {
        self.instructions = instructions;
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

    /// Returns the address of the current instruction. If it is the target of an
    /// execute instruction, this is the address of the target.
    #[inline(always)]
    pub fn instruction_address(&self) -> u64 {
        self.execute_target.unwrap_or_else(|| self.sequential_address())
    }

    /// Returns the address of the last instruction that came from the normal
    /// sequence. This can be an execute instruction.
    #[inline(always)]
    fn sequential_address(&self) -> u64 {
        self.psw.address.wrapping_sub(self.length.into()) & self.psw.address_mask
    }

    /// Continues at a different instruction.
    ///
    /// - `address`: the address of the instruction.
    #[inline(always)]
    pub fn branch(&mut self, address: u64) {
        self.breaking_event = self.sequential_address();
        self.psw.address = address & self.psw.address_mask;
    }

    /// Continues at an address relative to the current instruction.
    ///
    /// - `halfwords`: the distance from the start of the current instruction.
    #[inline(always)]
    pub fn branch_relative(&mut self, halfwords: i32) {
        self.branch(self.relative_address(halfwords));
    }

    /// Calculates an address relative to the current instruction.
    ///
    /// - `halfwords`: the distance from the start of the current instruction.
    #[inline(always)]
    pub fn relative_address(&self, halfwords: i32) -> u64 {
        let distance = i64::from(halfwords) * 2;
        self.instruction_address().wrapping_add_signed(distance) & self.psw.address_mask
    }

    /// Causes an exception if the CPU is in the problem state.
    #[inline(always)]
    pub fn require_supervisor(&self) -> Result<(), Trap> {
        if self.psw.has_state(Psw::PROBLEM) {
            return Err(ProgramCode::PRIVILEGED_OPERATION.into());
        }
        Ok(())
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

    /// Executes the instruction at an address, for an execute instruction.
    ///
    /// - `target`: the address of the instruction.
    /// - `modifier`: the function adds the one bits of this byte to byte 1.
    pub fn execute_at(&mut self, target: u64, modifier: u8) -> Result<(), Trap> {
        let fetched = self.fetch_instruction(target)?;
        let instruction = Instruction(fetched.0 | u64::from(modifier) << 48);
        // EXECUTE and EXECUTE RELATIVE LONG cannot be the target.
        let first = instruction.byte(0);
        if first == 0x44 || first == 0xC6 && instruction.byte(1) & 15 == 0 {
            return Err(ProgramCode::EXECUTE.into());
        }
        self.count += 1;
        self.execute_target = Some(target);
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
    fn step(&mut self, instructions: &InstructionSet<A>) {
        self.count += 1;
        let result = match self.fetch_instruction(self.psw.address) {
            Ok(instruction) => {
                self.advance(instruction.length());
                // The PSW already points to the next instruction. Thus a handler
                // writes the address only for a branch.
                instructions.find(instruction)(self, instruction)
            }
            Err(trap) => {
                // The length is not known. The architecture permits any length.
                self.advance(2);
                Err(trap)
            }
        };
        if let Err(trap) = result {
            self.program_interruption(trap.code);
        }
    }

    /// Moves the PSW to the next instruction.
    ///
    /// - `length`: the length of the current instruction, in bytes.
    #[inline(always)]
    fn advance(&mut self, length: u8) {
        self.length = length;
        self.psw.address = self.psw.address.wrapping_add(length.into()) & self.psw.address_mask;
    }
}

impl<A: Arch> Processor for Cpu<A> {
    fn architecture(&self) -> &'static str {
        A::NAME
    }

    fn initial_reset(&mut self) {
        self.psw = Psw::zero();
        self.length = 0;
        self.execute_target = None;
        self.breaking_event = 1;
        self.prefix = 0;
        self.halt = None;
        self.control = [0; 16];
        for &(register, value) in A::RESET_CONTROLS {
            self.control[register] = value;
        }
    }

    fn restart(&mut self) {
        self.halt = None;
        self.psw.interruption_code = 0;
        if let Err(trap) = self.exchange_psw(A::RESTART) {
            self.program_interruption(trap.code);
        }
    }

    fn start(&mut self) {
        // A PSW with the wait bit on keeps the CPU in the wait state.
        self.halt = self.halt_reason();
    }

    fn run(&mut self, budget: u64) -> Exit {
        let instructions = Arc::clone(&self.instructions);
        for _ in 0..budget {
            if let Some(exit) = self.halt {
                return exit;
            }
            self.step(&instructions);
        }
        self.halt.unwrap_or(Exit::Budget)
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

    fn absolute_address(&self, real: u64) -> u64 {
        self.absolute(real)
    }

    fn set_prefix(&mut self, address: u64) {
        self.prefix = address & !(A::PREFIX_SIZE - 1);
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
