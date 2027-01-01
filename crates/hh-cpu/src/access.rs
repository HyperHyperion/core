// SPDX-License-Identifier: QPL-1.0
// INLINE.H     (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2022
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from inline.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Storage accesses of the CPU: prefixing, protection, and operand access.
//!
//! An instruction gives a logical address. While address translation is off, the
//! logical address is a real address. Prefixing changes the real address into an
//! absolute address. This version does not contain address translation.

use std::ops::Range;

use hh_storage::{Addressing, KeyBlock};

use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::format::Instruction;
use crate::operand::{Operand, Word};
use crate::program::{ProgramCode, Trap};

/// What the CPU does with a storage operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The CPU reads the operand.
    Fetch,
    /// The CPU writes the operand.
    Store,
}

impl From<Addressing> for Trap {
    /// Changes a storage error into an addressing exception.
    ///
    /// - `_error`: the storage error.
    fn from(_error: Addressing) -> Self {
        ProgramCode::ADDRESSING.into()
    }
}

/// The absolute addresses of an operand that the CPU is permitted to access.
///
/// An operand has 256 bytes or less. Thus it is in one or two blocks, and the
/// blocks can be in different places.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    first: u64,
    /// The number of bytes in the first block.
    first_length: u64,
    second: u64,
}

impl Span {
    /// Returns the absolute address of one byte.
    ///
    /// - `offset`: the offset of the byte in the operand.
    #[inline(always)]
    pub fn at(&self, offset: u64) -> u64 {
        if offset < self.first_length {
            self.first + offset
        } else {
            self.second + (offset - self.first_length)
        }
    }

    /// Returns the absolute address and the offsets of each part of the operand.
    /// The second part is empty if the operand is in one block.
    ///
    /// - `length`: the number of bytes in the operand.
    #[inline(always)]
    fn parts(&self, length: usize) -> [(u64, Range<usize>); 2] {
        let first = length.min(self.first_length as usize);
        [(self.first, 0..first), (self.second, first..length)]
    }
}

/// The blocks that one instruction accessed.
///
/// An instruction that accesses the same blocks many times examines access to each of
/// them one time only. Make a new value for each instruction, because a different
/// instruction can change the rules for access.
///
/// - `COUNT`: the maximum number of blocks. Use the number of blocks in the operand.
#[derive(Clone, Copy, Debug)]
pub struct Blocks<const COUNT: usize> {
    access: Access,
    /// The logical address and the absolute address of each block.
    blocks: [(u64, u64); COUNT],
}

impl<const COUNT: usize> Blocks<COUNT> {
    /// Makes an empty list.
    ///
    /// - `access`: the type of access to all blocks.
    pub fn new(access: Access) -> Self {
        // No block has an odd address.
        Self { access, blocks: [(1, 0); COUNT] }
    }

    /// Changes a logical address into an absolute address. It examines access if the
    /// block is not in the list.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `address`: the logical address.
    #[inline(always)]
    pub fn absolute<A: Arch>(&mut self, cpu: &mut Cpu<A>, address: u64) -> Result<u64, Trap> {
        // Some protection rules apply to only a part of the first two blocks.
        if address < 0x2000 {
            return cpu.translate(address, self.access);
        }
        let offset = cpu.block_offset(address);
        let block = address - offset;
        let known = &mut self.blocks[(block / Cpu::<A>::BLOCK_SIZE) as usize % COUNT];
        if known.0 != block {
            *known = (block, cpu.translate(block, self.access)?);
        }
        Ok(known.1 + offset)
    }
}

impl<A: Arch> Cpu<A> {
    /// The number of bytes in the block that one storage key controls.
    const BLOCK_SIZE: u64 = match A::KEY_BLOCK {
        KeyBlock::TwoK => 0x800,
        KeyBlock::FourK => 0x1000,
    };

    /// Applies prefixing. The prefix area and the area at address zero change
    /// places.
    ///
    /// - `real`: a real address.
    #[inline(always)]
    pub(crate) fn absolute(&self, real: u64) -> u64 {
        let area = real & !(A::PREFIX_SIZE - 1);
        if area == 0 {
            real | self.prefix
        } else if area == self.prefix {
            real & (A::PREFIX_SIZE - 1)
        } else {
            real
        }
    }

    /// Returns true if a control register 0 bit is on, and the architecture has
    /// the protection function that the bit controls.
    ///
    /// - `bit`: a constant of [`Cr0`].
    #[inline(always)]
    fn protection_control(&self, bit: u64) -> bool {
        self.control[0] & A::PROTECTION_CONTROLS & bit != 0
    }

    /// Returns true if low-address protection prevents a store.
    ///
    /// - `address`: the logical address.
    #[inline(always)]
    fn is_low_address_protected(&self, address: u64) -> bool {
        address & !A::LOW_ADDRESSES == 0 && self.protection_control(Cr0::LOW_ADDRESS)
    }

    /// Returns true if the CPU is permitted to access a block.
    ///
    /// - `address`: the logical address.
    /// - `absolute`: the absolute address.
    /// - `psw_key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    #[inline(always)]
    fn is_permitted(&self, address: u64, absolute: u64, psw_key: u8, access: Access) -> bool {
        if access == Access::Store && self.is_low_address_protected(address) {
            return false;
        }
        if psw_key == 0 {
            return true;
        }
        let key = self.storage.keys().get(absolute, A::KEY_BLOCK);
        if key.access_control() == psw_key
            || key.access_control() == 0x90 && self.protection_control(Cr0::STORAGE_OVERRIDE)
        {
            return true;
        }
        access == Access::Fetch
            && (!key.is_fetch_protected()
                || address < 0x800 && self.protection_control(Cr0::FETCH_OVERRIDE))
    }

    /// Changes a logical address into an absolute address. It examines
    /// protection, and records the access in the storage key.
    ///
    /// - `address`: the logical address.
    /// - `access`: the type of access.
    #[inline(always)]
    fn translate(&mut self, address: u64, access: Access) -> Result<u64, Trap> {
        let absolute = self.absolute(address);
        if absolute >= self.storage.size() {
            return Err(ProgramCode::ADDRESSING.into());
        }
        if !self.is_permitted(address, absolute, self.psw.key, access) {
            self.protected_address = address & !(Self::BLOCK_SIZE - 1);
            return Err(ProgramCode::PROTECTION.into());
        }
        self.storage.keys().record_access(absolute, A::KEY_BLOCK, access == Access::Store);
        Ok(absolute)
    }

    /// Changes a real address into an absolute address. An address that main storage
    /// does not contain causes an addressing exception.
    ///
    /// - `real`: the real address.
    pub fn absolute_in_storage(&self, real: u64) -> Result<u64, Trap> {
        let absolute = self.absolute(real);
        if absolute >= self.storage.size() {
            return Err(ProgramCode::ADDRESSING.into());
        }
        Ok(absolute)
    }

    /// Tells which accesses to an address an access key permits.
    ///
    /// - `address`: the logical address.
    /// - `key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    pub fn permits(&self, address: u64, key: u8, access: Access) -> Result<bool, Trap> {
        let absolute = self.absolute_in_storage(address)?;
        Ok(self.is_permitted(address, absolute, key, access))
    }

    /// Writes zeros to a 4K block. Only low-address protection applies.
    ///
    /// - `real`: a real address in the block.
    pub fn clear_block(&mut self, real: u64) -> Result<(), Trap> {
        let block = real & !0xFFF;
        let absolute = self.absolute_in_storage(block)?;
        if self.is_low_address_protected(block) {
            self.protected_address = block;
            return Err(ProgramCode::PROTECTION.into());
        }
        Ok(self.storage.write(absolute, &[0; 0x1000])?)
    }

    /// Finds the absolute addresses of an operand, and examines access to all of
    /// it. Thus an instruction can find each exception before it changes storage.
    ///
    /// - `address`: the logical address of the first byte.
    /// - `length`: the number of bytes, 1 to 256.
    /// - `access`: the type of access.
    #[inline]
    pub fn span(&mut self, address: u64, length: u64, access: Access) -> Result<Span, Trap> {
        debug_assert!((1..=256).contains(&length));
        let first = self.translate(address, access)?;
        let first_length = self.block_remainder(address);
        let second = if length > first_length {
            let next = address.wrapping_add(first_length) & self.psw.address_mask;
            self.translate(next, access)?
        } else {
            first
        };
        Ok(Span { first, first_length, second })
    }

    /// Returns the number of bytes from the start of its block to an address.
    ///
    /// - `address`: the logical address.
    #[inline(always)]
    pub fn block_offset(&self, address: u64) -> u64 {
        address % Self::BLOCK_SIZE
    }

    /// Returns the number of bytes from an address to the end of its block.
    ///
    /// - `address`: the logical address.
    #[inline(always)]
    pub fn block_remainder(&self, address: u64) -> u64 {
        Self::BLOCK_SIZE - self.block_offset(address)
    }

    /// Returns true if an operand is in one block.
    ///
    /// - `address`: the logical address of the first byte.
    /// - `length`: the number of bytes.
    #[inline(always)]
    fn is_in_one_block(address: u64, length: u64) -> bool {
        address % Self::BLOCK_SIZE + length <= Self::BLOCK_SIZE
    }

    /// Reads a storage operand.
    ///
    /// - `M`: the type of the operand.
    /// - `address`: the logical address of the first byte.
    #[inline(always)]
    pub fn fetch<M: Operand>(&mut self, address: u64) -> Result<M, Trap> {
        if Self::is_in_one_block(address, M::SIZE) {
            let absolute = self.translate(address, Access::Fetch)?;
            return Ok(M::load(&self.storage, absolute)?);
        }
        let mut bytes = [0; 8];
        self.fetch_bytes(address, &mut bytes[8 - M::SIZE as usize..])?;
        Ok(M::from_bits(u64::from_be_bytes(bytes)))
    }

    /// Writes a storage operand.
    ///
    /// - `address`: the logical address of the first byte.
    /// - `value`: the operand.
    #[inline(always)]
    pub fn store<M: Operand>(&mut self, address: u64, value: M) -> Result<(), Trap> {
        if Self::is_in_one_block(address, M::SIZE) {
            let absolute = self.translate(address, Access::Store)?;
            return Ok(value.store(&self.storage, absolute)?);
        }
        self.store_bytes(address, &value.to_bits().to_be_bytes()[8 - M::SIZE as usize..])
    }

    /// Reads bytes from storage.
    ///
    /// - `address`: the logical address of the first byte.
    /// - `into`: the buffer to fill, 1 to 256 bytes.
    pub fn fetch_bytes(&mut self, address: u64, into: &mut [u8]) -> Result<(), Trap> {
        let span = self.span(address, into.len() as u64, Access::Fetch)?;
        self.read_span(span, into)
    }

    /// Writes bytes to storage. If it causes an exception, it writes nothing.
    ///
    /// - `address`: the logical address of the first byte.
    /// - `from`: the bytes, 1 to 256.
    pub fn store_bytes(&mut self, address: u64, from: &[u8]) -> Result<(), Trap> {
        let span = self.span(address, from.len() as u64, Access::Store)?;
        self.write_span(span, from)
    }

    /// Reads an operand after the CPU examined access to it.
    ///
    /// - `span`: the absolute addresses of the operand.
    /// - `into`: the buffer to fill. It has the same length as the operand.
    #[inline]
    pub fn read_span(&self, span: Span, into: &mut [u8]) -> Result<(), Trap> {
        for (address, offsets) in span.parts(into.len()) {
            if !offsets.is_empty() {
                self.storage.read(address, &mut into[offsets])?;
            }
        }
        Ok(())
    }

    /// Writes an operand after the CPU examined access to it.
    ///
    /// - `span`: the absolute addresses of the operand.
    /// - `from`: the bytes. They have the same length as the operand.
    #[inline]
    pub fn write_span(&self, span: Span, from: &[u8]) -> Result<(), Trap> {
        for (address, offsets) in span.parts(from.len()) {
            if !offsets.is_empty() {
                self.storage.write(address, &from[offsets])?;
            }
        }
        Ok(())
    }

    /// Replaces a storage operand if it is equal to an expected value, as one
    /// interlocked operation. It returns the operand before the change.
    ///
    /// - `address`: the logical address. It must be a multiple of the size.
    /// - `expected`: the value that the operand must have.
    /// - `new`: the new value.
    pub fn compare_and_swap<W: Word>(
        &mut self,
        address: u64,
        expected: W,
        new: W,
    ) -> Result<W, Trap> {
        self.require_alignment(address, W::SIZE)?;
        let absolute = self.translate(address, Access::Store)?;
        Ok(expected.compare_and_swap(new, &self.storage, absolute)?)
    }

    /// Changes a storage operand, and returns the operand before the change. If the
    /// address is a multiple of the size, this is one interlocked operation.
    ///
    /// - `address`: the logical address.
    /// - `change`: calculates the new operand from the old operand. It can run more
    ///   than once if other CPUs change the same operand.
    pub fn change<W: Word>(&mut self, address: u64, change: impl Fn(W) -> W) -> Result<W, Trap> {
        if !address.is_multiple_of(W::SIZE) {
            let old = self.fetch(address)?;
            self.store(address, change(old))?;
            return Ok(old);
        }
        let absolute = self.translate(address, Access::Store)?;
        let mut old = W::load(&self.storage, absolute)?;
        loop {
            let current = old.compare_and_swap(change(old), &self.storage, absolute)?;
            if current == old {
                return Ok(old);
            }
            old = current;
        }
    }

    /// Returns the absolute address of an operand of 16 bytes. Its address must be a
    /// multiple of 16. Use it with the `u128` operations of [`Cpu::storage`].
    ///
    /// - `address`: the logical address.
    /// - `access`: the type of access.
    pub fn quadword(&mut self, address: u64, access: Access) -> Result<u64, Trap> {
        self.require_alignment(address, 16)?;
        self.translate(address, access)
    }

    /// Changes one byte in storage as one interlocked operation, and returns the
    /// byte before the change.
    ///
    /// - `address`: the logical address of the byte.
    /// - `change`: calculates the new byte from the old byte.
    #[inline(always)]
    pub fn update(&mut self, address: u64, change: impl Fn(u8) -> u8) -> Result<u8, Trap> {
        let absolute = self.translate(address, Access::Store)?;
        Ok(self.storage.update(absolute, change)?)
    }

    /// Fetches an instruction.
    ///
    /// - `address`: the logical address of the instruction.
    #[inline(always)]
    pub(crate) fn fetch_instruction(&mut self, address: u64) -> Result<Instruction, Trap> {
        self.require_alignment(address, 2)?;
        if Self::is_in_one_block(address, 6) {
            let absolute = self.translate(address, Access::Fetch)?;
            let storage = &*self.storage;
            return Self::assemble(|offset| Ok(storage.load(absolute + offset)?));
        }
        // The instruction can continue in the next block. Thus examine each
        // halfword, but only if the instruction contains it.
        let mask = self.psw.address_mask;
        Self::assemble(|offset| self.fetch(address.wrapping_add(offset) & mask))
    }

    /// Makes an instruction from its halfwords.
    ///
    /// - `halfword`: reads the halfword at an offset from the first byte.
    #[inline(always)]
    fn assemble(mut halfword: impl FnMut(u64) -> Result<u16, Trap>) -> Result<Instruction, Trap> {
        let first = halfword(0)?;
        let length = Instruction::length_of((first >> 8) as u8);
        let mut bits = u64::from(first) << 48;
        if length > 2 {
            bits |= u64::from(halfword(2)?) << 32;
        }
        if length > 4 {
            bits |= u64::from(halfword(4)?) << 16;
        }
        Ok(Instruction(bits))
    }
}
