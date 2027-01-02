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
//! An instruction gives a logical address and its address space: a [`Location`]. While
//! address translation is off, the logical address is a real address. Otherwise, the
//! module [`translation`](crate::translation) changes it into a real address. Prefixing
//! then changes the real address into an absolute address.

use std::ops::Range;

use hh_storage::{Addressing, KeyBlock, StorageKey};

use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::format::Instruction;
use crate::operand::{Operand, Word};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::space::{Location, Space};
use crate::translation::Mapping;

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

/// The translation tables or the access list did not permit the store.
const TRANSLATION_PROTECTION: u64 = 0x04;
/// The access list did not permit the store (z/Architecture only).
const ACCESS_LIST_PROTECTION: u64 = 0x08;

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

impl Span {
    /// Returns the absolute address of an operand that is in one block.
    ///
    /// - `length`: the number of bytes in the operand.
    #[inline(always)]
    pub fn in_one_block(&self, length: u64) -> Option<u64> {
        (length <= self.first_length).then_some(self.first)
    }

    /// Returns true if two operands contain the same byte of main storage.
    ///
    /// - `length`: the number of bytes in this operand.
    /// - `other`: the other operand.
    /// - `other_length`: the number of bytes in the other operand.
    pub fn intersects(&self, length: u64, other: &Self, other_length: u64) -> bool {
        self.parts(length as usize).into_iter().any(|(start, offsets)| {
            let end = start + offsets.len() as u64;
            other
                .parts(other_length as usize)
                .into_iter()
                .any(|(other, offsets)| start.max(other) < end.min(other + offsets.len() as u64))
        })
    }
}

/// Tells if an instruction that stores bytes from left to right changes source bytes
/// that it did not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    /// The stores do not change such bytes.
    None,
    /// The target starts this number of bytes after the start of the source.
    Distance(u64),
    /// The stores change such bytes, but the distance is not the same for all of them.
    /// This is possible only if two logical addresses select the same block.
    Irregular,
}

impl Overlap {
    /// Compares the places of two operands in main storage.
    ///
    /// - `target`, `source`: the operands.
    /// - `length`: the number of bytes in each operand.
    #[inline(always)]
    pub fn new(target: &Span, source: &Span, length: u64) -> Self {
        if length <= target.first_length.min(source.first_length) {
            let distance = target.first.wrapping_sub(source.first);
            return if (1..length).contains(&distance) {
                Self::Distance(distance)
            } else {
                Self::None
            };
        }
        Self::of_parts(target, source, length)
    }

    /// Does the function of [`Overlap::new`] if an operand is in two blocks.
    ///
    /// - `target`, `source`, `length`: see [`Overlap::new`].
    fn of_parts(target: &Span, source: &Span, length: u64) -> Self {
        let parts = |span: &Span| {
            span.parts(length as usize).map(|(address, offsets)| {
                (address as i64, offsets.start as i64, offsets.len() as i64)
            })
        };
        let mut result = None;
        for (target, target_offset, target_length) in parts(target) {
            for (source, source_offset, source_length) in parts(source) {
                let is_apart = target + target_length <= source || source + source_length <= target;
                if is_apart || target_length == 0 || source_length == 0 {
                    continue;
                }
                // The instruction reads a common byte this number of bytes after its store.
                let distance = (target - target_offset) - (source - source_offset);
                if result.is_some_and(|other| other != distance) {
                    return Self::Irregular;
                }
                result = Some(distance);
            }
        }
        match result {
            Some(distance @ 1..) => Self::Distance(distance as u64),
            _ => Self::None,
        }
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
    space: Space,
    /// The logical address and the absolute address of each block.
    blocks: [(u64, u64); COUNT],
}

impl<const COUNT: usize> Blocks<COUNT> {
    /// Makes an empty list.
    ///
    /// - `access`: the type of access to all blocks.
    /// - `space`: the address space of all blocks.
    pub fn new(access: Access, space: Space) -> Self {
        // No block has an odd address.
        Self { access, space, blocks: [(1, 0); COUNT] }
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
            return cpu.reach(self.space.at(address), Cpu::<A>::BLOCK_SIZE, self.access);
        }
        let offset = cpu.block_offset(address);
        let block = address - offset;
        let known = &mut self.blocks[(block / Cpu::<A>::BLOCK_SIZE) as usize % COUNT];
        if known.0 != block {
            *known = (block, cpu.reach(self.space.at(block), Cpu::<A>::BLOCK_SIZE, self.access)?);
        }
        Ok(known.1 + offset)
    }
}

impl<A: Arch> Cpu<A> {
    /// The number of bytes in the block that one storage key controls.
    pub(crate) const BLOCK_SIZE: u64 = match A::KEY_BLOCK {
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
    /// - `mapping`: the result of address translation.
    #[inline(always)]
    pub(crate) fn is_low_address_protected(&self, address: u64, mapping: &Mapping) -> bool {
        address & !A::LOW_ADDRESSES == 0
            && self.protection_control(Cr0::LOW_ADDRESS)
            && !mapping.is_private
    }

    /// Returns true if the CPU is permitted to access a block.
    ///
    /// - `address`: the logical address.
    /// - `mapping`: the result of address translation.
    /// - `absolute`: the absolute address.
    /// - `psw_key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    #[inline(always)]
    fn is_permitted(
        &self,
        address: u64,
        mapping: &Mapping,
        absolute: u64,
        psw_key: u8,
        access: Access,
    ) -> bool {
        if access == Access::Store
            && (mapping.is_protected() || self.is_low_address_protected(address, mapping))
        {
            return false;
        }
        if psw_key == 0 {
            return true;
        }
        self.is_key_permitted(self.storage.keys().get(absolute, A::KEY_BLOCK), psw_key, access)
            || access == Access::Fetch
                && address < 0x800
                && self.protection_control(Cr0::FETCH_OVERRIDE)
                && !mapping.is_private
    }

    /// Compares an access key with a storage key. It returns true if the access is permitted.
    ///
    /// - `key`: the storage key.
    /// - `psw_key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    #[inline(always)]
    pub(crate) fn is_key_permitted(&self, key: StorageKey, psw_key: u8, access: Access) -> bool {
        psw_key == 0
            || key.access_control() == psw_key
            || key.access_control() == 0x90 && self.protection_control(Cr0::STORAGE_OVERRIDE)
            || access == Access::Fetch && !key.is_fetch_protected()
    }

    /// Changes a logical address into an absolute address. It examines
    /// protection, and records the access in the storage key.
    ///
    /// - `at`: the logical address.
    /// - `access`: the type of access.
    #[inline(always)]
    pub(crate) fn translate(&mut self, at: Location, access: Access) -> Result<u64, Trap> {
        if at.space != Space::REAL && A::translates(&self.psw) {
            // The CPU fetches each instruction. Thus make that path the fastest.
            if at.space == Space::INSTRUCTION {
                return self.translate_inline(at, access);
            }
            return self.translate_virtual(at, access);
        }
        // The compiler removes the rules that do not apply to a real address.
        self.examine(at, &Mapping::of_real(at.address), access)
    }

    /// Does the function of [`Cpu::translate`] for an operand. In a transaction, the result
    /// is the address of the private copy.
    ///
    /// - `at`: the logical address.
    /// - `length`: the number of bytes, 1 or more. The function ignores bytes after the end
    ///   of the block.
    /// - `access`: the type of access.
    #[inline(always)]
    fn reach(&mut self, at: Location, length: u64, access: Access) -> Result<u64, Trap> {
        let absolute = self.find_or_examine(at, access)?;
        if self.checks_accesses {
            return self.reach_with_checks(at, absolute, length, access);
        }
        Ok(absolute)
    }

    /// Does the function of [`Cpu::translate`], but uses the saved result if there is one.
    ///
    /// - `at`, `access`: see [`Cpu::translate`].
    #[inline(always)]
    fn find_or_examine(&mut self, at: Location, access: Access) -> Result<u64, Trap> {
        if !at.space.is_selected_by_psw() {
            return self.translate(at, access);
        }
        let (rules, keys) = (self.psw.access_rules(), self.storage.keys().version());
        match self.accesses.find(at.address, rules, keys, access) {
            Some(absolute) => Ok(absolute),
            None => self.examine_and_save(at, rules, keys, access),
        }
    }

    /// Does the function of [`Cpu::translate`], and saves the result for the next access.
    ///
    /// - `at`, `access`: see [`Cpu::translate`].
    /// - `rules`: see [`Psw::access_rules`].
    /// - `keys`: the version of the storage keys.
    #[inline(never)]
    fn examine_and_save(
        &mut self,
        at: Location,
        rules: u32,
        keys: u32,
        access: Access,
    ) -> Result<u64, Trap> {
        let absolute = self.translate(at, access)?;
        // In the access-register mode, the PSW does not select the address space.
        let uses_access_register =
            self.psw.space == Psw::ACCESS_REGISTER_MODE && A::translates(&self.psw);
        if !uses_access_register && self.is_same_for_block(at.address, access) {
            self.accesses.insert(at.address, rules, keys, access, absolute);
        }
        Ok(absolute)
    }

    /// Returns true if a permitted access shows that the CPU is permitted to access the full
    /// block.
    ///
    /// - `address`: the logical address.
    /// - `access`: the type of access.
    #[inline(always)]
    fn is_same_for_block(&self, address: u64, access: Access) -> bool {
        // These rules apply to only a part of the first two blocks.
        address >= 0x2000
            || match access {
                Access::Store => !self.protection_control(Cr0::LOW_ADDRESS),
                Access::Fetch => !self.protection_control(Cr0::FETCH_OVERRIDE) || self.psw.key == 0,
            }
    }

    /// Does the function of [`Cpu::reach`] in a transaction, or if the control program wants
    /// events for storage accesses.
    ///
    /// - `at`, `length`, `access`: see [`Cpu::reach`].
    /// - `absolute`: the absolute address.
    #[cold]
    fn reach_with_checks(
        &mut self,
        at: Location,
        absolute: u64,
        length: u64,
        access: Access,
    ) -> Result<u64, Trap> {
        if self.events.watches_accesses() {
            self.record_access(at, length, access);
        }
        if self.transaction.is_active() {
            return self.redirect(at, absolute, length, access);
        }
        Ok(absolute)
    }

    /// Does the function of [`Cpu::translate`] for a virtual address.
    ///
    /// - `at`, `access`: see [`Cpu::translate`].
    fn translate_virtual(&mut self, at: Location, access: Access) -> Result<u64, Trap> {
        self.translate_inline(at, access)
    }

    /// Does the function of [`Cpu::translate_virtual`] in the code of the caller.
    ///
    /// - `at`, `access`: see [`Cpu::translate`].
    #[inline(always)]
    fn translate_inline(&mut self, at: Location, access: Access) -> Result<u64, Trap> {
        match self.map(at) {
            Ok(mapping) => self.examine(at, &mapping, access),
            Err(fault) => Err(self.translation_exception(fault, at, Some(access))),
        }
    }

    /// Applies prefixing and protection, and records the access in the storage key.
    /// Returns the absolute address.
    ///
    /// - `at`: the logical address.
    /// - `mapping`: the result of address translation.
    /// - `access`: the type of access.
    #[inline(always)]
    fn examine(&mut self, at: Location, mapping: &Mapping, access: Access) -> Result<u64, Trap> {
        let absolute = self.absolute(mapping.real);
        if absolute >= self.limit {
            return self.examine_outside(at, mapping, absolute, access);
        }
        self.examine_block(at, mapping, absolute, access)
    }

    /// Does the function of [`Cpu::examine`] for an address after [`Cpu::limit`].
    ///
    /// - `at`, `mapping`, `access`: see [`Cpu::examine`].
    /// - `absolute`: the absolute address.
    fn examine_outside(
        &mut self,
        at: Location,
        mapping: &Mapping,
        absolute: u64,
        access: Access,
    ) -> Result<u64, Trap> {
        let place = self.locate(absolute, access)?;
        self.examine_block(at, mapping, place, access)
    }

    /// Examines protection, and records the access in the storage key. Returns the absolute
    /// address.
    ///
    /// - `at`, `mapping`, `access`: see [`Cpu::examine`].
    /// - `absolute`: the place of the operand in main storage.
    #[inline(always)]
    fn examine_block(
        &mut self,
        at: Location,
        mapping: &Mapping,
        absolute: u64,
        access: Access,
    ) -> Result<u64, Trap> {
        if !self.is_permitted(at.address, mapping, absolute, self.psw.key, access) {
            return Err(self.protection_exception(at, mapping, access));
        }
        self.storage.keys().record_access(absolute, A::KEY_BLOCK, access == Access::Store);
        Ok(absolute)
    }

    /// Records the data about a protection exception for the interruption.
    ///
    /// - `at`: the logical address.
    /// - `mapping`: the result of address translation.
    /// - `access`: the type of access.
    #[cold]
    pub(crate) fn protection_exception(
        &mut self,
        at: Location,
        mapping: &Mapping,
        access: Access,
    ) -> Trap {
        self.access_identification = self.access_identification_of(at.space);
        let mut address = at.address & !(Self::BLOCK_SIZE - 1);
        if access == Access::Store && mapping.is_protected() {
            address |= TRANSLATION_PROTECTION;
            if A::PSW_SIZE == 16 && mapping.is_list_protected {
                address |= ACCESS_LIST_PROTECTION;
            }
        }
        if at.space != Space::REAL && A::translates(&self.psw) {
            address |= self.space_identification(at.space);
        }
        self.translation_address = address;
        ProgramCode::PROTECTION.into()
    }

    /// Returns the place of an absolute address in main storage. This is the same address,
    /// but not for the CPU of a virtual machine. An address that main storage does not
    /// contain causes an addressing exception.
    ///
    /// - `absolute`: the absolute address.
    /// - `access`: the type of access.
    #[inline(always)]
    pub(crate) fn locate(&self, absolute: u64, access: Access) -> Result<u64, Trap> {
        if absolute < self.limit { Ok(absolute) } else { self.locate_outside(absolute, access) }
    }

    /// Does the function of [`Cpu::locate`] for an address after [`Cpu::limit`].
    ///
    /// - `absolute`, `access`: see [`Cpu::locate`].
    #[cold]
    fn locate_outside(&self, absolute: u64, access: Access) -> Result<u64, Trap> {
        match &self.host {
            Some(host) => host.locate(absolute, access),
            None => Err(ProgramCode::ADDRESSING.into()),
        }
    }

    /// Changes a real address into an absolute address, and returns its place in main
    /// storage. An address that main storage does not contain causes an addressing exception.
    ///
    /// - `real`: the real address.
    /// - `access`: the type of access. The function does not examine the storage key.
    pub fn absolute_in_storage(&self, real: u64, access: Access) -> Result<u64, Trap> {
        self.locate(self.absolute(real), access)
    }

    /// Tells if an access key permits an access.
    ///
    /// - `address`: the logical address.
    /// - `mapping`: the result of address translation.
    /// - `key`: the access key, in the high four bits.
    /// - `access`: the type of access.
    pub fn permits(
        &self,
        address: u64,
        mapping: &Mapping,
        key: u8,
        access: Access,
    ) -> Result<bool, Trap> {
        let absolute = self.absolute_in_storage(mapping.real, Access::Fetch)?;
        let is_host_protected = access == Access::Store
            && self.host.as_ref().is_some_and(|h| h.is_protected(self.absolute(mapping.real)));
        Ok(!is_host_protected && self.is_permitted(address, mapping, absolute, key, access))
    }

    /// Writes zeros to a 4K block. Only low-address protection applies.
    ///
    /// - `real`: a real address in the block.
    pub fn clear_block(&mut self, real: u64) -> Result<(), Trap> {
        let block = real & !0xFFF;
        let absolute = self.absolute_in_storage(block, Access::Store)?;
        let mapping = Mapping::of_real(block);
        if self.is_low_address_protected(block, &mapping) {
            return Err(self.protection_exception(Space::REAL.at(block), &mapping, Access::Store));
        }
        Ok(self.storage.write(absolute, &[0; 0x1000])?)
    }

    /// Finds the absolute addresses of an operand, and examines access to all of
    /// it. Thus an instruction can find each exception before it changes storage.
    ///
    /// - `at`: the place of the first byte.
    /// - `length`: the number of bytes, 1 to the size of a block. Thus the operand is
    ///   in one or two blocks.
    /// - `access`: the type of access.
    #[inline(always)]
    pub fn span(&mut self, at: Location, length: u64, access: Access) -> Result<Span, Trap> {
        debug_assert!((1..=Self::BLOCK_SIZE).contains(&length));
        let first_length = self.block_remainder(at.address);
        if length > first_length {
            return self.span_of_two_blocks(at, length, access);
        }
        let first = self.reach(at, length, access)?;
        Ok(Span { first, first_length, second: first })
    }

    /// Does the function of [`Cpu::span`] for an operand that is in two blocks.
    ///
    /// - `at`, `length`, `access`: see [`Cpu::span`].
    #[inline(never)]
    fn span_of_two_blocks(
        &mut self,
        at: Location,
        length: u64,
        access: Access,
    ) -> Result<Span, Trap> {
        let first = self.reach(at, length, access)?;
        let first_length = self.block_remainder(at.address);
        let second = self.reach(self.after(at, first_length), length - first_length, access)?;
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
    /// - `at`: the place of the operand.
    #[inline(always)]
    pub fn fetch<M: Operand>(&mut self, at: Location) -> Result<M, Trap> {
        if Self::is_in_one_block(at.address, M::SIZE) {
            let absolute = self.reach(at, M::SIZE, Access::Fetch)?;
            return Ok(M::load(&self.storage, absolute)?);
        }
        Ok(M::from_bits(self.fetch_from_blocks(at, M::SIZE)?))
    }

    /// Reads an operand that is in two blocks, as an unsigned number.
    ///
    /// - `at`: the place of the operand.
    /// - `size`: the number of bytes, 1 to 8.
    #[cold]
    fn fetch_from_blocks(&mut self, at: Location, size: u64) -> Result<u64, Trap> {
        let mut bytes = [0; 8];
        self.fetch_bytes(at, &mut bytes[8 - size as usize..])?;
        Ok(u64::from_be_bytes(bytes))
    }

    /// Writes a storage operand.
    ///
    /// - `at`: the place of the operand.
    /// - `value`: the operand.
    #[inline(always)]
    pub fn store<M: Operand>(&mut self, at: Location, value: M) -> Result<(), Trap> {
        if Self::is_in_one_block(at.address, M::SIZE) {
            let absolute = self.reach(at, M::SIZE, Access::Store)?;
            return Ok(value.store(&self.storage, absolute)?);
        }
        self.store_to_blocks(at, M::SIZE, value.to_bits())
    }

    /// Writes an operand that is in two blocks.
    ///
    /// - `at`: the place of the operand.
    /// - `size`: the number of bytes, 1 to 8.
    /// - `value`: the operand, as an unsigned number.
    #[cold]
    fn store_to_blocks(&mut self, at: Location, size: u64, value: u64) -> Result<(), Trap> {
        self.store_bytes(at, &value.to_be_bytes()[8 - size as usize..])
    }

    /// Reads bytes from storage.
    ///
    /// - `at`: the place of the operand.
    /// - `into`: the buffer to fill, 1 to 256 bytes.
    pub fn fetch_bytes(&mut self, at: Location, into: &mut [u8]) -> Result<(), Trap> {
        let span = self.span(at, into.len() as u64, Access::Fetch)?;
        self.read_span(span, into)
    }

    /// Writes bytes to storage. If it causes an exception, it writes nothing.
    ///
    /// - `at`: the place of the operand.
    /// - `from`: the bytes, 1 to 256.
    pub fn store_bytes(&mut self, at: Location, from: &[u8]) -> Result<(), Trap> {
        let span = self.span(at, from.len() as u64, Access::Store)?;
        self.write_span(span, from)
    }

    /// Reads a small number of bytes that the compiler knows. This is faster than
    /// [`Cpu::fetch_bytes`].
    ///
    /// - `at`: the place of the operand.
    /// - `into`: the buffer to fill.
    #[inline]
    pub fn fetch_array<const N: usize>(
        &mut self,
        at: Location,
        into: &mut [u8; N],
    ) -> Result<(), Trap> {
        if Self::is_in_one_block(at.address, N as u64) {
            let absolute = self.reach(at, N as u64, Access::Fetch)?;
            return Ok(self.storage.read(absolute, into)?);
        }
        self.fetch_bytes(at, into)
    }

    /// Writes a small number of bytes that the compiler knows. This is faster than
    /// [`Cpu::store_bytes`]. If it causes an exception, it writes nothing.
    ///
    /// - `at`: the place of the operand.
    /// - `from`: the bytes.
    #[inline]
    pub fn store_array<const N: usize>(
        &mut self,
        at: Location,
        from: &[u8; N],
    ) -> Result<(), Trap> {
        if Self::is_in_one_block(at.address, N as u64) {
            let absolute = self.reach(at, N as u64, Access::Store)?;
            return Ok(self.storage.write(absolute, from)?);
        }
        self.store_bytes(at, from)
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

    /// Reads an operand as one integer, after the CPU examined access to it. This is faster
    /// than [`Cpu::read_span`] for an operand with a variable length.
    ///
    /// - `span`: the absolute addresses of the operand.
    /// - `length`: the number of bytes, 1 to 16.
    #[inline]
    pub fn read_integer(&self, span: Span, length: u64) -> Result<u128, Trap> {
        let bits = 8 * length as u32;
        if length > span.first_length {
            let mut bytes = [0; 16];
            self.read_span(span, &mut bytes[16 - length as usize..])?;
            return Ok(u128::from_be_bytes(bytes));
        }
        // Load the doublewords that contain the operand, from right to left.
        let last = span.first + length - 1;
        let mut doubleword = last & !7;
        let mut value = u128::from(self.storage.load::<u64>(doubleword)?);
        let bytes_after = (doubleword + 7 - last) as u32;
        value >>= 8 * bytes_after;
        let mut loaded = 64 - 8 * bytes_after;
        while loaded < bits {
            doubleword -= 8;
            value |= u128::from(self.storage.load::<u64>(doubleword)?) << loaded;
            loaded += 64;
        }
        Ok(value & (u128::MAX >> (u128::BITS - bits)))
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
    /// - `at`: the place of the operand. It must be a multiple of the size.
    /// - `expected`: the value that the operand must have.
    /// - `new`: the new value.
    pub fn compare_and_swap<W: Word>(
        &mut self,
        at: Location,
        expected: W,
        new: W,
    ) -> Result<W, Trap> {
        self.require_alignment(at.address, W::SIZE)?;
        let absolute = self.reach(at, W::SIZE, Access::Store)?;
        Ok(expected.compare_and_swap(new, &self.storage, absolute)?)
    }

    /// Changes a storage operand, and returns the operand before the change. If the
    /// address is a multiple of the size, this is one interlocked operation.
    ///
    /// - `at`: the place of the operand.
    /// - `change`: calculates the new operand from the old operand. It can run more
    ///   than once if other CPUs change the same operand.
    pub fn change<W: Word>(&mut self, at: Location, change: impl Fn(W) -> W) -> Result<W, Trap> {
        if !at.address.is_multiple_of(W::SIZE) {
            let old = self.fetch(at)?;
            self.store(at, change(old))?;
            return Ok(old);
        }
        let absolute = self.reach(at, W::SIZE, Access::Store)?;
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
    /// - `at`: the place of the operand.
    /// - `access`: the type of access.
    pub fn quadword(&mut self, at: Location, access: Access) -> Result<u64, Trap> {
        self.require_alignment(at.address, 16)?;
        self.reach(at, 16, access)
    }

    /// Changes one byte in storage as one interlocked operation, and returns the
    /// byte before the change.
    ///
    /// - `at`: the place of the byte.
    /// - `change`: calculates the new byte from the old byte.
    #[inline(always)]
    pub fn update(&mut self, at: Location, change: impl Fn(u8) -> u8) -> Result<u8, Trap> {
        let absolute = self.reach(at, 1, Access::Store)?;
        Ok(self.storage.update(absolute, change)?)
    }

    /// Fetches an instruction.
    ///
    /// - `address`: the logical address of the instruction.
    pub(crate) fn fetch_instruction(&mut self, address: u64) -> Result<Instruction, Trap> {
        let bytes = self.fetch_halfwords(address)?;
        Ok(Instruction::from_bytes(bytes, Instruction::length_of((bytes >> 56) as u8)))
    }

    /// Fetches the bytes of an instruction. They are in the high bits of the result. The bits
    /// after the end of the instruction have no meaning.
    ///
    /// - `address`: the logical address of the instruction.
    #[inline(always)]
    pub(crate) fn fetch_halfwords(&mut self, address: u64) -> Result<u64, Trap> {
        let absolute = match self.accesses.find_code(address, self.psw.access_rules()) {
            Some(absolute) => absolute,
            None if Self::is_in_one_block(address, 6) => self.find_code_block(address)?,
            None => return Ok(self.fetch_from_two_blocks(address)?.0),
        };
        Ok(self.storage.load_halfwords(absolute)?)
    }

    /// Returns the absolute address of an instruction, and saves the place of its block for
    /// the next instructions.
    ///
    /// - `address`: the logical address of the instruction.
    #[inline(never)]
    fn find_code_block(&mut self, address: u64) -> Result<u64, Trap> {
        self.require_alignment(address, 2)?;
        let absolute = self.translate(Space::INSTRUCTION.at(address), Access::Fetch)?;
        if self.is_same_for_block(address, Access::Fetch) {
            self.accesses.insert_code(address, self.psw.access_rules(), absolute);
        }
        Ok(absolute)
    }

    /// Fetches an instruction that can continue in the next block.
    ///
    /// - `address`: the logical address of the instruction.
    #[inline(never)]
    fn fetch_from_two_blocks(&mut self, address: u64) -> Result<Instruction, Trap> {
        self.require_alignment(address, 2)?;
        let at = Space::INSTRUCTION.at(address);
        // Examine each halfword, but only if the instruction contains it.
        Self::assemble(|offset| self.fetch(self.after(at, offset)))
    }

    /// Fetches an instruction for [`Cpu::step_with_checks`]. A transaction can contain a
    /// changed copy of the instruction.
    ///
    /// - `address`: the logical address of the instruction.
    pub(crate) fn fetch_with_checks(&mut self, address: u64) -> Result<Instruction, Trap> {
        if !self.transaction.is_active() {
            return self.fetch_instruction(address);
        }
        self.fetch_in_transaction(address).inspect_err(|_| self.transaction.note_fetch_exception())
    }

    /// Does the function of [`Cpu::fetch_with_checks`] in a transaction.
    ///
    /// - `address`: the logical address of the instruction.
    fn fetch_in_transaction(&mut self, address: u64) -> Result<Instruction, Trap> {
        self.require_alignment(address, 2)?;
        let at = Space::INSTRUCTION.at(address);
        let first = self.translate(at, Access::Fetch)?;
        Self::assemble(|offset| {
            let absolute = if Self::is_in_one_block(address, offset + 2) {
                first + offset
            } else {
                self.translate(self.after(at, offset), Access::Fetch)?
            };
            let view = self.transaction_view(absolute);
            Ok(self.storage.load(view)?)
        })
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
