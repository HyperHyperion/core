// SPDX-License-Identifier: QPL-1.0
// TRACE.C      (C) Copyright Jan Jaeger, 2000-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from trace.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The trace table.
//!
//! A control program can request that the CPU writes an entry in a table for each branch,
//! for each change of the address space, for each change to or from the 64-bit mode, and
//! for each `TRACE` instruction. Control register 12 contains the address of the next entry
//! and one bit for each of these functions.
//!
//! [`TraceEntry`] makes the contents of an entry. The functions of [`Cpu`] examine the
//! control bits, and write the entries.

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::{ProgramCode, Trap};
use crate::psw::{AddressMode, Psw};
use crate::space::Space;
use crate::translation::Mapping;

/// The fields of control register 12 in an architecture. A field is zero if the
/// architecture does not have the function.
#[derive(Clone, Copy, Debug)]
pub struct TraceControls {
    /// Trace each branch.
    pub branch: u64,
    /// Trace each change to or from the 64-bit mode.
    pub mode: u64,
    /// Trace each change of the address space.
    pub space: u64,
    /// Trace each `TRACE` instruction.
    pub explicit: u64,
    /// The real address of the next entry.
    pub address: u64,
}

impl TraceControls {
    /// An architecture without a trace table.
    pub const NONE: Self = Self { branch: 0, mode: 0, space: 0, explicit: 0, address: 0 };
}

/// The size of the largest entry, in bytes. `TRACG` makes it for 16 registers.
const LARGEST_ENTRY: usize = 144;

/// The contents of one entry of the trace table, or of two entries that one instruction
/// makes.
///
/// The high half of the first byte is the type of the entry. The low half is the number of
/// words after the first one, but only for the entries that the CPU makes automatically.
#[derive(Clone, Copy, Debug)]
pub struct TraceEntry {
    bytes: [u8; LARGEST_ENTRY],
    length: usize,
    /// The CPU must have space for this number of bytes in the table.
    reserved: usize,
}

/// An address in a trace entry. It uses one or two words.
#[derive(Clone, Copy, Debug)]
struct TraceAddress {
    /// The address. For the 31-bit mode, bit 32 is one.
    value: u64,
    is_64_bit: bool,
}

impl TraceAddress {
    /// Reads the address and the address mode of a PSW.
    ///
    /// - `psw`: the PSW.
    fn new(psw: &Psw) -> Self {
        let mode = psw.mode();
        let basic = if mode == AddressMode::Bits31 { 0x8000_0000 } else { 0 };
        Self { value: psw.address | basic, is_64_bit: mode.is_64_bit() }
    }

    /// Adds the problem-state bit of a PSW in the low bit.
    ///
    /// - `psw`: the PSW.
    fn with_state(mut self, psw: &Psw) -> Self {
        self.value = self.value & !1 | u64::from(psw.has_state(Psw::PROBLEM));
        self
    }

    /// Returns true if the address does not fit in one word.
    fn is_long(self) -> bool {
        self.value >> 32 != 0
    }
}

impl TraceEntry {
    /// Starts an entry.
    ///
    /// - `first`: the first word, without the number of words.
    fn new(first: u32) -> Self {
        let mut entry = Self { bytes: [0; LARGEST_ENTRY], length: 0, reserved: 0 };
        entry.push(first);
        entry
    }

    /// Adds a word.
    ///
    /// - `word`: the word.
    fn push(&mut self, word: u32) {
        self.bytes[self.length..self.length + 4].copy_from_slice(&word.to_be_bytes());
        self.length += 4;
        self.reserved = self.length;
    }

    /// Adds an address in one word, or in two words.
    ///
    /// - `address`: the address.
    /// - `is_long`: true to use two words.
    fn push_address(&mut self, address: u64, is_long: bool) {
        if is_long {
            self.push((address >> 32) as u32);
        }
        self.push(address as u32);
    }

    /// Writes the number of words into the first byte.
    fn finish(mut self) -> Self {
        self.bytes[0] |= (self.length / 4 - 1) as u8;
        self
    }

    /// Makes the entry for a branch.
    ///
    /// - `next`: the PSW after the branch.
    fn branch(next: &Psw) -> Self {
        let TraceAddress { value, is_64_bit } = TraceAddress::new(next);
        if value > 0x7FFF_FFFF && is_64_bit {
            let mut entry = Self::new(0x50C0_0000);
            entry.push_address(value, true);
            return entry.finish();
        }
        let has_31_bits = next.mode() != AddressMode::Bits24;
        Self::new(value as u32 | if has_31_bits { 0x8000_0000 } else { 0 })
    }

    /// Makes the entry for a change to or from the 64-bit mode.
    ///
    /// - `is_branch`: true if the entry contains the address of a branch, and false if it
    ///   contains the address of the next instruction in sequence.
    /// - `old`: the PSW before the change.
    /// - `next`: the PSW after the change.
    fn mode_switch(is_branch: bool, old: &Psw, next: &Psw) -> Self {
        let address = TraceAddress::new(if is_branch { next } else { old });
        let options = u32::from(is_branch) << 3
            | u32::from(address.is_long()) << 2
            | 2
            | u32::from(next.mode().is_64_bit());
        let mut entry = Self::new(0x5000_0000 | options << 20);
        entry.push_address(address.value, address.is_long());
        entry.finish()
    }

    /// Makes the entry for `BSG`.
    ///
    /// - `token`: the access-list-entry token of the address space.
    /// - `next`: the PSW after the branch.
    fn subspace(token: u32, next: &Psw) -> Self {
        // Bit 7 tells which access list the token uses.
        let mut entry = Self::new(0x4000_0000 | token >> 1 & 0x80_0000 | token & 0x7F_FFFF);
        let address = TraceAddress::new(next);
        entry.push_address(address.value, address.is_64_bit);
        entry.finish()
    }

    /// Makes the entry for `PC`.
    ///
    /// - `number`: the operand address, which contains the number.
    /// - `is_long`: true if the number has more than 20 bits.
    /// - `old`: the PSW before the call.
    /// - `next`: the PSW after the call.
    fn call(number: u32, is_long: bool, old: &Psw, next: &Psw) -> Self {
        let first = 0x2000_0000 | u32::from(old.key) << 16;
        let address = TraceAddress::new(old).with_state(old);
        if !is_long {
            let mut entry = Self::new(first | number & 0xF_FFFF);
            entry.push_address(address.value, address.is_64_bit);
            return entry.finish();
        }
        let options = 8
            | u32::from(address.is_long()) << 2
            | u32::from(address.is_64_bit) << 1
            | u32::from(next.mode().is_64_bit());
        let mut entry = Self::new(first | options << 16);
        entry.push_address(address.value, address.is_long());
        entry.push(number);
        entry.finish()
    }

    /// Makes the entry for `PR`.
    ///
    /// - `space`: the number of the new primary address space.
    /// - `old`: the PSW before the return.
    /// - `next`: the PSW after the return.
    fn program_return(space: u16, old: &Psw, next: &Psw) -> Self {
        let target = TraceAddress::new(next).with_state(next);
        let source = TraceAddress::new(old);
        let options = |address: TraceAddress| {
            u32::from(address.is_64_bit) << 1 | u32::from(address.is_long())
        };
        let first = u32::from(old.key) << 16 | (options(target) << 2 | options(source)) << 16;
        let mut entry = Self::new(0x3000_0000 | first | u32::from(space));
        entry.push_address(target.value, target.is_long());
        entry.push_address(source.value, source.is_long());
        entry.finish()
    }

    /// Makes the entry for `PT` or `PTI`.
    ///
    /// - `has_instance`: true for `PTI`.
    /// - `space`: the number of the new primary address space.
    /// - `operand`: the second operand, which contains the address of the branch.
    /// - `old`: the PSW before the branch.
    fn transfer(has_instance: bool, space: u16, operand: u64, old: &Psw) -> Self {
        let is_64_bit = old.mode().is_64_bit();
        let is_long = is_64_bit && operand >> 32 != 0;
        let options = u32::from(is_64_bit) << 3 | u32::from(is_long) << 2 | u32::from(has_instance);
        let first = u32::from(old.key) << 16 | options << 16 | u32::from(space);
        let mut entry = Self::new(0x3000_0000 | first);
        entry.push_address(operand, is_long);
        entry.finish()
    }

    /// Makes the entry for `SSAR` or `SSAIR`.
    ///
    /// - `has_instance`: true for `SSAIR`.
    /// - `space`: the number of the new secondary address space.
    fn secondary_space(has_instance: bool, space: u16) -> Self {
        Self::new(0x1000_0000 | u32::from(has_instance) << 16 | u32::from(space))
    }

    /// Makes the entry for `TRACE` or `TRACG`.
    ///
    /// - `is_long`: true for `TRACG`, which uses 64 bits of each register and more bits of
    ///   the clock.
    /// - `clock`: the time-of-day clock.
    /// - `operand`: the operand of the instruction.
    /// - `registers`: the contents of the registers.
    pub(crate) fn explicit(
        is_long: bool,
        clock: u64,
        operand: u32,
        registers: impl ExactSizeIterator<Item = u64>,
    ) -> Self {
        let first = 0x7000_0000 | (registers.len() as u32 - 1) << 24;
        let high = (clock >> 32) as u32;
        let mut entry;
        if is_long {
            entry = Self::new(first | 0x80_0000 | high >> 16);
            entry.push((clock >> 16) as u32);
            entry.push((clock << 16) as u32);
        } else {
            entry = Self::new(first | high & 0xFFFF);
            entry.push(clock as u32);
        }
        entry.push(operand);
        for register in registers {
            entry.push_address(register, is_long);
        }
        // The table must have space for all 16 registers.
        entry.reserved = if is_long { LARGEST_ENTRY } else { 76 };
        entry
    }

    /// Adds a second entry after this one.
    ///
    /// - `second`: the second entry.
    fn followed_by(mut self, second: &Self) -> Self {
        let length = self.length + second.length;
        self.bytes[self.length..length].copy_from_slice(&second.bytes[..second.length]);
        self.length = length;
        self.reserved = length;
        self
    }
}

/// A trace entry that the CPU can write without an exception. See [`Cpu::commit_trace`].
#[derive(Clone, Copy, Debug)]
#[must_use]
pub(crate) struct PendingTrace {
    entry: TraceEntry,
    absolute: u64,
}

impl<A: Arch> Cpu<A> {
    /// Returns true if the control program requests a type of trace entry.
    ///
    /// - `control`: a field of [`Arch::TRACING`].
    #[inline(always)]
    pub fn is_tracing(&self, control: u64) -> bool {
        self.control[12] & control != 0
    }

    /// Examines the place of a new trace entry. Thus the instruction can find each exception
    /// before its first change.
    ///
    /// - `entry`: the entry.
    #[cold]
    fn prepare_trace(&mut self, entry: TraceEntry) -> Result<PendingTrace, Trap> {
        let real = self.control[12] & A::TRACING.address;
        let mapping = Mapping::of_real(real);
        if self.is_low_address_protected(real, &mapping) {
            return Err(self.protection_exception(Space::REAL.at(real), &mapping, Access::Store));
        }
        let absolute = self.absolute_in_storage(real, Access::Store)?;
        if (real & 0xFFF) + entry.reserved as u64 > 0xFFF {
            return Err(ProgramCode::TRACE_TABLE.into());
        }
        Ok(PendingTrace { entry, absolute })
    }

    /// Writes a trace entry, and moves the address in control register 12 to the next one.
    ///
    /// - `trace`: the entry, or `None` if the control program does not request one.
    pub(crate) fn commit_trace(&mut self, trace: Option<PendingTrace>) -> Result<(), Trap> {
        let Some(PendingTrace { entry, absolute }) = trace else { return Ok(()) };
        self.storage.keys().record_access(absolute, A::KEY_BLOCK, true);
        self.storage.write(absolute, &entry.bytes[..entry.length])?;
        // The entry does not cross a block. Thus there is no carry into the high bits.
        self.control[12] += entry.length as u64;
        Ok(())
    }

    /// Writes a trace entry. The instruction must not find an exception after this.
    ///
    /// - `entry`: the entry.
    #[cold]
    pub(crate) fn trace(&mut self, entry: TraceEntry) -> Result<(), Trap> {
        let trace = self.prepare_trace(entry)?;
        self.commit_trace(Some(trace))
    }

    /// Examines the place of the trace entry for a branch.
    ///
    /// - `next`: the PSW after the branch.
    pub(crate) fn prepare_branch_trace(
        &mut self,
        next: &Psw,
    ) -> Result<Option<PendingTrace>, Trap> {
        if !self.is_tracing(A::TRACING.branch) {
            return Ok(None);
        }
        self.prepare_trace(TraceEntry::branch(next)).map(Some)
    }

    /// Writes the trace entry for a branch that does not change the address mode.
    ///
    /// - `address`: the address of the branch.
    #[inline(always)]
    pub fn trace_branch(&mut self, address: u64) -> Result<(), Trap> {
        if !self.is_tracing(A::TRACING.branch) {
            return Ok(());
        }
        let next = Psw { address: address & self.psw.address_mask, ..self.psw };
        self.trace(TraceEntry::branch(&next))
    }

    /// Writes the trace entry for [`Cpu::branch_in_mode`].
    ///
    /// - `address`: the address of the branch.
    pub(crate) fn trace_branch_in_mode(&mut self, address: u64) -> Result<(), Trap> {
        let trace = self.prepare_branch_trace(&self.psw_in_mode(address))?;
        self.commit_trace(trace)
    }

    /// Writes the trace entry for an instruction that can change the address mode. There is
    /// no entry if the 64-bit mode does not start or stop.
    ///
    /// - `next`: the PSW after the instruction.
    pub(crate) fn trace_mode_switch(&mut self, next: &Psw) -> Result<(), Trap> {
        if !self.has_mode_trace(next) {
            return Ok(());
        }
        self.trace(TraceEntry::mode_switch(false, &self.psw, next))
    }

    /// Returns true if the control program requests a trace entry for a change of the
    /// address mode, and the 64-bit mode starts or stops.
    ///
    /// - `next`: the PSW after the instruction.
    fn has_mode_trace(&self, next: &Psw) -> bool {
        self.is_tracing(A::TRACING.mode) && next.mode().is_64_bit() != self.psw.mode().is_64_bit()
    }

    /// Writes the trace entry for a branch that can change the address mode. The
    /// instruction makes one entry for the two events.
    ///
    /// - `next`: the PSW after the branch.
    pub(crate) fn trace_branch_and_mode(&mut self, next: &Psw) -> Result<(), Trap> {
        let has_branch_trace = self.is_tracing(A::TRACING.branch);
        if self.has_mode_trace(next) {
            self.trace(TraceEntry::mode_switch(has_branch_trace, &self.psw, next))
        } else if has_branch_trace {
            self.trace(TraceEntry::branch(next))
        } else {
            Ok(())
        }
    }

    /// Writes the trace entry for `BSG`. The entry for the change of the address space also
    /// replaces the entry for the branch.
    ///
    /// - `token`: the access-list-entry token of the address space.
    /// - `next`: the PSW after the branch.
    pub(crate) fn trace_subspace(&mut self, token: u32, next: &Psw) -> Result<(), Trap> {
        if self.is_tracing(A::TRACING.space) {
            self.trace(TraceEntry::subspace(token, next))
        } else if self.is_tracing(A::TRACING.branch) {
            self.trace(TraceEntry::branch(next))
        } else {
            Ok(())
        }
    }

    /// Examines the place of the trace entries for `PC`.
    ///
    /// - `number`: the operand address, which contains the number.
    /// - `is_long`: true if the number has more than 20 bits.
    /// - `next`: the PSW after the call.
    pub(crate) fn prepare_call_trace(
        &mut self,
        number: u32,
        is_long: bool,
        next: &Psw,
    ) -> Result<Option<PendingTrace>, Trap> {
        let call = self
            .is_tracing(A::TRACING.space)
            .then(|| TraceEntry::call(number, is_long, &self.psw, next));
        let mode =
            self.has_mode_trace(next).then(|| TraceEntry::mode_switch(false, &self.psw, next));
        let entry = match (call, mode) {
            // The entry for a long number also shows the change of the address mode.
            (Some(call), Some(mode)) if !is_long => call.followed_by(&mode),
            (Some(entry), _) | (None, Some(entry)) => entry,
            (None, None) => return Ok(None),
        };
        self.prepare_trace(entry).map(Some)
    }

    /// Writes the trace entry for `PR`.
    ///
    /// - `space`: the number of the new primary address space, or `None` if the return is
    ///   not from a program call.
    /// - `next`: the PSW after the return.
    pub(crate) fn trace_return(&mut self, space: Option<u16>, next: &Psw) -> Result<(), Trap> {
        match space {
            Some(space) if self.is_tracing(A::TRACING.space) => {
                self.trace(TraceEntry::program_return(space, &self.psw, next))
            }
            _ => self.trace_mode_switch(next),
        }
    }

    /// Writes the trace entry for `PT` or `PTI`.
    ///
    /// - `has_instance`: true for `PTI`.
    /// - `space`: the number of the new primary address space.
    /// - `operand`: the second operand, which contains the address of the branch.
    pub(crate) fn trace_transfer(
        &mut self,
        has_instance: bool,
        space: u16,
        operand: u64,
    ) -> Result<(), Trap> {
        if !self.is_tracing(A::TRACING.space) {
            return Ok(());
        }
        self.trace(TraceEntry::transfer(has_instance, space, operand, &self.psw))
    }

    /// Writes the trace entry for `SSAR` or `SSAIR`.
    ///
    /// - `has_instance`: true for `SSAIR`.
    /// - `space`: the number of the new secondary address space.
    pub(crate) fn trace_secondary_space(
        &mut self,
        has_instance: bool,
        space: u16,
    ) -> Result<(), Trap> {
        if !self.is_tracing(A::TRACING.space) {
            return Ok(());
        }
        self.trace(TraceEntry::secondary_space(has_instance, space))
    }
}
