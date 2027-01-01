// SPDX-License-Identifier: QPL-1.0
// STACK.C      (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from stack.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The linkage stack.
//!
//! The linkage stack is in the home address space. A branch or a program call can put the
//! state of the program on it, and a program return restores the state. The stack has
//! one or more sections. Each section starts with a header, and ends with a trailer that
//! points to the next section. Each item ends with a descriptor of 8 bytes, and control
//! register 15 contains the address of the descriptor of the current entry.

use crate::access::{Access, Span};
use crate::arch::{Arch, Esa390, ZArch};
use crate::cpu::Cpu;
use crate::format::Register;
use crate::operand::Word;
use crate::program::{ProgramCode, Trap};
use crate::psw::{AddressMode, Psw};
use crate::space::Space;

/// The size of a descriptor, a header link and a trailer link.
const DOUBLEWORD: u64 = 8;
/// The size of the largest entry.
const LARGEST_ENTRY: usize = 296;

/// The format of the linkage stack in an architecture.
pub trait StackFormat: Arch {
    /// The size of an entry, with its descriptor.
    const ENTRY_SIZE: usize;
    /// The offset of the access registers in an entry.
    const ACCESS_REGISTERS: usize;
    /// The offset of the second half of the PSW, if it has one.
    const PSW_END: Option<usize>;
    /// The bits of an address in the stack.
    const ADDRESS: u64;
    /// The number that is added to the type of each descriptor.
    const TYPE_BASE: u8;

    /// Reads a link from a header or a trailer. It returns `None` if the link is not valid.
    ///
    /// - `link`: the contents.
    fn linked(link: u64) -> Option<u64>;

    /// Returns the contents of a header with a link to an entry.
    ///
    /// - `old`: the old contents.
    /// - `address`: the address of the descriptor of the entry.
    fn link_to(old: u64, address: u64) -> u64;
}

impl StackFormat for Esa390 {
    const ENTRY_SIZE: usize = 168;
    const ACCESS_REGISTERS: usize = 64;
    const PSW_END: Option<usize> = None;
    const ADDRESS: u64 = 0x7FFF_FFF8;
    const TYPE_BASE: u8 = 0;

    fn linked(link: u64) -> Option<u64> {
        (link & 0x8000_0000 != 0).then_some(link & Self::ADDRESS)
    }

    fn link_to(old: u64, address: u64) -> u64 {
        // The control program can use the first word.
        old & !0xFFFF_FFFF | 0x8000_0000 | address
    }
}

impl StackFormat for ZArch {
    const ENTRY_SIZE: usize = LARGEST_ENTRY;
    const ACCESS_REGISTERS: usize = 224;
    const PSW_END: Option<usize> = Some(168);
    const ADDRESS: u64 = !7;
    const TYPE_BASE: u8 = 8;

    fn linked(link: u64) -> Option<u64> {
        (link & 1 != 0).then_some(link & Self::ADDRESS)
    }

    fn link_to(_old: u64, address: u64) -> u64 {
        address | 1
    }
}

/// The type of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// `BAKR` made the entry.
    Branch = 4,
    /// `PC` made the entry.
    Call = 5,
}

/// The type of a header.
const HEADER: u8 = 1;
/// The control program does not permit a return from the entry.
const NO_RETURN: u8 = 0x80;

/// The descriptor of an item in the stack.
#[derive(Clone, Copy, Debug)]
struct Descriptor([u8; 8]);

impl Descriptor {
    /// Makes a descriptor for a new entry.
    ///
    /// - `kind`: the type of the entry.
    /// - `section`: the number of the section.
    /// - `free`: the number of free bytes after the entry.
    fn new<A: StackFormat>(kind: EntryKind, section: u8, free: u16) -> Self {
        let [high, low] = free.to_be_bytes();
        Self([kind as u8 | A::TYPE_BASE, section, high, low, 0, 0, 0, 0])
    }

    /// Returns the type, without the base of the architecture.
    fn kind<A: StackFormat>(self) -> u8 {
        (self.0[0] & 0x7F) ^ A::TYPE_BASE
    }

    /// Returns the number of free bytes after the item.
    fn free(self) -> u16 {
        u16::from_be_bytes([self.0[2], self.0[3]])
    }

    /// Changes the size of the next entry.
    ///
    /// - `size`: the size, or zero if there is no next entry.
    fn with_next(mut self, size: u16) -> Self {
        self.0[4..6].copy_from_slice(&size.to_be_bytes());
        self
    }
}

/// The use of the current entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryUse {
    /// Only read or change data in the entry.
    Inspect,
    /// Return, and remove the entry.
    Return,
}

/// An entry of the linkage stack.
#[derive(Clone, Copy, Debug)]
pub struct StackEntry {
    /// The address of the descriptor.
    address: u64,
    /// The type.
    pub kind: EntryKind,
    bytes: [u8; LARGEST_ENTRY],
}

impl StackEntry {
    /// The offset of the key mask, the address-space numbers and the authorization index.
    pub const AUTHORITY: usize = 128;
    /// The offset of the PSW.
    pub const PSW: usize = 136;
    /// The offset of the called address, or of the called space and the program number.
    pub const CALLED: usize = 144;
    /// The offset of the field that the program can change.
    pub const MODIFIABLE: usize = 152;
    /// The offset of the instance numbers of the address spaces, z/Architecture only.
    pub const INSTANCES: usize = 176;

    /// Reads a word.
    ///
    /// - `offset`: the offset in the entry.
    pub fn word(&self, offset: usize) -> u32 {
        (self.doubleword(offset) >> 32) as u32
    }

    /// Reads a doubleword.
    ///
    /// - `offset`: the offset in the entry.
    pub fn doubleword(&self, offset: usize) -> u64 {
        u64::from_be_bytes(*self.bytes[offset..].first_chunk().expect("the offset is a constant"))
    }

    /// Writes a field.
    ///
    /// - `offset`: the offset in the entry.
    /// - `bytes`: the contents.
    fn set(&mut self, offset: usize, bytes: &[u8]) {
        self.bytes[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    /// Loads general registers and the access registers with the same numbers.
    ///
    /// - `W`: the part of each general register that changes.
    /// - `cpu`: the CPU.
    /// - `first`, `last`: the first and the last register. Register 0 comes after
    ///   register 15.
    pub fn load_registers<A: StackFormat, W: Word>(
        &self,
        cpu: &mut Cpu<A>,
        first: Register,
        last: Register,
    ) {
        let size = register_size::<A>();
        let mut register = first;
        loop {
            let value = self.doubleword(register.index() * size) >> (64 - 8 * size);
            cpu.set_register(register, W::from_register(value));
            let access = self.word(A::ACCESS_REGISTERS + register.index() * 4);
            cpu.set_access_register(register, access);
            if register == last {
                break;
            }
            register = register.next();
        }
    }

    /// Returns the PSW in storage format.
    pub fn psw<A: StackFormat>(&self) -> [u8; 16] {
        let second = A::PSW_END.map_or(0, |offset| self.doubleword(offset));
        (u128::from(self.doubleword(Self::PSW)) << 64 | u128::from(second)).to_be_bytes()
    }
}

/// Returns the number of bytes in a general register.
const fn register_size<A: Arch>() -> usize {
    A::PSW_SIZE / 2
}

/// The data that the instruction gives for a new entry.
#[derive(Clone, Copy, Debug)]
pub struct NewEntry {
    /// The type.
    pub kind: EntryKind,
    /// The PSW for the return.
    pub psw: Psw,
    /// The called address, or the called space and the program number.
    pub called: u64,
}

impl<A: StackFormat> Cpu<A> {
    /// Examines access to a part of the stack.
    ///
    /// - `address`: the address of the first byte in the home address space.
    /// - `length`: the number of bytes.
    /// - `access`: the type of access.
    fn stack_span(&mut self, address: u64, length: usize, access: Access) -> Result<Span, Trap> {
        // The address mode and the access key of the program do not apply.
        let largest = if A::PSW_SIZE == 16 { AddressMode::Bits64 } else { AddressMode::Bits31 };
        let change = |psw: &mut Psw| {
            psw.key = 0;
            psw.set_mode(largest);
        };
        let at = Space::HOME.at(address & largest.mask());
        self.with_psw(change, |cpu| cpu.span(at, length as u64, access))
    }

    /// Reads a doubleword of the stack.
    ///
    /// - `address`: the address.
    fn stack_doubleword(&mut self, address: u64) -> Result<[u8; 8], Trap> {
        let span = self.stack_span(address, 8, Access::Fetch)?;
        let mut bytes = [0; 8];
        self.read_span(span, &mut bytes)?;
        Ok(bytes)
    }

    /// Causes an exception if the program cannot use the linkage stack in this mode.
    ///
    /// - `is_permitted`: tells if the instruction can execute in an address-space mode. Its
    ///   parameter is [`Psw::space`].
    pub fn require_stack(&self, is_permitted: impl Fn(u8) -> bool) -> Result<(), Trap> {
        let has_stack = A::has_address_space_function(self.control[0]);
        if has_stack && A::translates(&self.psw) && is_permitted(self.psw.space) {
            return Ok(());
        }
        Err(ProgramCode::SPECIAL_OPERATION.into())
    }

    /// Puts the state of the program on the stack.
    ///
    /// - `new`: the data that the CPU registers do not contain.
    pub(crate) fn push_on_stack(&mut self, new: &NewEntry) -> Result<(), Trap> {
        let size = A::ENTRY_SIZE as u16;
        let current = self.control[15] & A::ADDRESS;
        let mut address = current;
        let mut descriptor = Descriptor(self.stack_doubleword(address)?);
        let mut header = None;
        let free = descriptor.free();
        if free < size {
            // Continue in the next section.
            if free & 7 != 0 {
                return Err(ProgramCode::STACK_SPECIFICATION.into());
            }
            let trailer = address.wrapping_add(DOUBLEWORD + u64::from(free));
            let link = u64::from_be_bytes(self.stack_doubleword(trailer)?);
            address = A::linked(link).ok_or(ProgramCode::STACK_FULL)?;
            descriptor = Descriptor(self.stack_doubleword(address)?);
            if descriptor.free() < size {
                return Err(ProgramCode::STACK_SPECIFICATION.into());
            }
            header = Some(self.stack_span(address.wrapping_sub(DOUBLEWORD), 8, Access::Store)?);
        }

        // Find each exception before the first change to storage.
        let start = address.wrapping_add(DOUBLEWORD);
        let entry_span = self.stack_span(start, A::ENTRY_SIZE, Access::Store)?;
        let descriptor_span = self.stack_span(address, 8, Access::Store)?;
        if let Some(span) = header {
            let mut old = [0; 8];
            self.read_span(span, &mut old)?;
            let link = A::link_to(u64::from_be_bytes(old), current);
            self.write_span(span, &link.to_be_bytes())?;
        }
        let next = Descriptor::new::<A>(new.kind, descriptor.0[1], descriptor.free() - size);
        let entry = self.make_entry(new, next);
        self.write_span(entry_span, &entry.bytes[..A::ENTRY_SIZE])?;
        self.write_span(descriptor_span, &descriptor.with_next(size).0)?;
        self.control[15] = address.wrapping_add(size.into()) & A::ADDRESS;
        Ok(())
    }

    /// Makes an entry from the state of the CPU.
    ///
    /// - `new`: the data that the CPU registers do not contain.
    /// - `descriptor`: the descriptor of the entry.
    fn make_entry(&self, new: &NewEntry, descriptor: Descriptor) -> StackEntry {
        let mut entry = StackEntry { address: 0, kind: new.kind, bytes: [0; LARGEST_ENTRY] };
        let size = register_size::<A>();
        for number in 0..16 {
            let register = Register::new(number as u8);
            entry.set(number * size, &self.register::<u64>(register).to_be_bytes()[8 - size..]);
            entry.set(
                A::ACCESS_REGISTERS + number * 4,
                &self.access_register(register).to_be_bytes(),
            );
        }
        // The key mask and the secondary space, the extended index, and the primary space.
        let authority = self.control[3] << 32 | self.control[8] & 0xFFFF_0000;
        let authority = authority | self.control[4] & 0xFFFF;
        entry.set(StackEntry::AUTHORITY, &authority.to_be_bytes());
        let mut psw = [0; 16];
        A::encode_psw(&new.psw, 0, &mut psw);
        entry.set(StackEntry::PSW, &psw[..8]);
        if let Some(offset) = A::PSW_END {
            entry.set(offset, &psw[8..]);
        }
        entry.set(StackEntry::CALLED, &new.called.to_be_bytes());
        if self.uses_instances() {
            let instances = self.control[3] & !0xFFFF_FFFF | self.control[4] >> 32;
            entry.set(StackEntry::INSTANCES, &instances.to_be_bytes());
        }
        entry.set(A::ENTRY_SIZE - 8, &descriptor.0);
        entry
    }

    /// Reads the current entry of the stack.
    ///
    /// - `purpose`: the use of the entry.
    pub fn current_entry(&mut self, purpose: EntryUse) -> Result<StackEntry, Trap> {
        let is_return = purpose == EntryUse::Return;
        self.require_stack(|space| match space {
            Psw::SECONDARY_SPACE_MODE => false,
            Psw::HOME_SPACE_MODE => !is_return,
            _ => true,
        })?;
        let require_return = |descriptor: Descriptor| {
            if is_return && descriptor.0[0] & NO_RETURN != 0 {
                return Err(Trap::from(ProgramCode::STACK_OPERATION));
            }
            Ok(())
        };

        let mut address = self.control[15] & A::ADDRESS;
        let mut descriptor = Descriptor(self.stack_doubleword(address)?);
        if descriptor.kind::<A>() == HEADER {
            // The current entry is the last one of the section before.
            require_return(descriptor)?;
            let header = self.stack_doubleword(address.wrapping_sub(DOUBLEWORD))?;
            address = A::linked(u64::from_be_bytes(header)).ok_or(ProgramCode::STACK_EMPTY)?;
            descriptor = Descriptor(self.stack_doubleword(address)?);
            if descriptor.kind::<A>() == HEADER {
                return Err(ProgramCode::STACK_SPECIFICATION.into());
            }
        }
        let kind = match descriptor.kind::<A>() {
            4 => EntryKind::Branch,
            5 => EntryKind::Call,
            _ => return Err(ProgramCode::STACK_TYPE.into()),
        };
        require_return(descriptor)?;

        let mut entry = StackEntry { address, kind, bytes: [0; LARGEST_ENTRY] };
        let start = address.wrapping_sub(A::ENTRY_SIZE as u64 - DOUBLEWORD);
        let span = self.stack_span(start, A::ENTRY_SIZE, Access::Fetch)?;
        self.read_span(span, &mut entry.bytes[..A::ENTRY_SIZE])?;
        Ok(entry)
    }

    /// Writes the field of the current entry that the program can change.
    ///
    /// - `entry`: the current entry.
    /// - `value`: the new contents.
    pub fn modify_entry(&mut self, entry: &StackEntry, value: u64) -> Result<(), Trap> {
        let start = entry.address.wrapping_sub(A::ENTRY_SIZE as u64 - DOUBLEWORD);
        let field = start.wrapping_add(StackEntry::MODIFIABLE as u64);
        let span = self.stack_span(field, 8, Access::Store)?;
        self.write_span(span, &value.to_be_bytes())
    }

    /// Examines access to the item before an entry. [`Cpu::remove_entry`] changes it.
    ///
    /// - `entry`: the entry.
    pub(crate) fn examine_previous(&mut self, entry: &StackEntry) -> Result<Previous, Trap> {
        let address = entry.address.wrapping_sub(A::ENTRY_SIZE as u64) & A::ADDRESS;
        let span = self.stack_span(address, 8, Access::Store)?;
        Ok(Previous { address, span })
    }

    /// Removes the current entry from the stack.
    ///
    /// - `previous`: the item before the entry.
    pub(crate) fn remove_entry(&mut self, previous: &Previous) -> Result<(), Trap> {
        let mut descriptor = [0; 8];
        self.read_span(previous.span, &mut descriptor)?;
        self.write_span(previous.span, &Descriptor(descriptor).with_next(0).0)?;
        self.control[15] = previous.address;
        Ok(())
    }
}

/// The item before the current entry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Previous {
    address: u64,
    span: Span,
}
