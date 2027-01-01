// SPDX-License-Identifier: QPL-1.0
// CMPSC_2012.C (C) Copyright "Fish" (David B. Trout), 2012-2019
//              (c) Bernard van der Helm, 2000-2012
// CMPSCPUT.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// Translated to Rust from cmpsc_2012.c and cmpscput.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Compression of characters into symbols.

use super::dictionary::{Children, CompressionEntry};
use super::{Call, DATA_EXCEPTION, LONGEST_SYMBOL, Output, PART};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::Trap;

/// The maximum number of children that the instruction examines for one symbol.
const MAXIMUM_CHILDREN: usize = 260;

/// A child that agrees with the source.
struct Child {
    symbol: usize,
    /// The entry, if the child can have children.
    entry: Option<CompressionEntry>,
}

/// The search for the longest symbol that agrees with the source.
struct Search<'a> {
    call: &'a mut Call,
    /// The number of characters that agree.
    length: usize,
    /// The number of children that the search examined.
    examined: usize,
}

impl Call {
    /// Compresses characters into the next part of the result. It returns the condition
    /// code if an operand ends.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `output`: the buffer for the part.
    pub(super) fn compress<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        output: &mut Output,
    ) -> Result<Option<u8>, Trap> {
        let mut written = 0;
        while written < PART {
            if self.position.source.length == 0 {
                return Ok(Some(0));
            }
            if self.position.target.length < self.symbol_bytes() {
                return Ok(Some(1));
            }
            let mut search = Search { call: self, length: 1, examined: 0 };
            let symbol = search.find_symbol(cpu)?;
            let read = search.length;
            if read > LONGEST_SYMBOL {
                return Err(DATA_EXCEPTION);
            }
            let symbol = self.translate(cpu, symbol)?;
            if written == 0 {
                // The bits before the first symbol do not change.
                let first: u8 = match self.position.bit {
                    0 => 0,
                    bit => cpu.fetch::<u8>(self.position.target.location())? & !(0xFF >> bit),
                };
                output[0] = first;
            }
            // Write the symbol, and zeros after it.
            let bits = symbol << (u32::BITS - self.symbol_bits) >> self.position.bit;
            let bits = bits | u32::from(output[written]) << 24;
            output[written..written + 4].copy_from_slice(&bits.to_be_bytes());

            self.position.source.skip(cpu, read as u64);
            let count = self.next_symbol();
            self.position.target.skip(cpu, count);
            written += count as usize;
        }
        Ok(None)
    }

    /// Changes a symbol with the table of the program.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `symbol`: the symbol.
    fn translate<A: Arch>(&self, cpu: &mut Cpu<A>, symbol: usize) -> Result<u32, Trap> {
        let Some(table) = self.translation else { return Ok(symbol as u32) };
        let translated: u16 = cpu.fetch(cpu.after(table, 2 * symbol as u64))?;
        Ok(translated.into())
    }
}

impl Search<'_> {
    /// Finds the longest symbol. The search starts at the symbol of the first character,
    /// and continues with a child while one agrees with the source.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn find_symbol<A: Arch>(&mut self, cpu: &mut Cpu<A>) -> Result<usize, Trap> {
        let mut symbol = (self.call.read_source(cpu, 0, 1)? >> 56) as usize;
        let mut entry = self.entry(cpu, symbol)?;
        while let Some(child) = self.find_child(cpu, entry)? {
            symbol = child.symbol;
            self.length += 1;
            let Some(child_entry) = child.entry else { break };
            self.length += child_entry.additional().len();
            entry = child_entry;
        }
        Ok(symbol)
    }

    /// Finds the child of a symbol that agrees with the next characters of the source.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `parent`: the entry of the symbol.
    fn find_child<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        parent: CompressionEntry,
    ) -> Result<Option<Child>, Trap> {
        if !parent.has_children() || self.call.position.source.length <= self.length as u64 {
            return Ok(None);
        }
        let next = (self.call.read_source(cpu, self.length, 1)? >> 56) as u8;
        let mut children = parent.children();
        let mut count = children.characters.len();
        let mut equal = children.characters.equal_to(next);

        // The first children can have the same first character, but different additional
        // characters. Only in this case, the search continues after a child that does
        // not agree.
        for number in 0..count {
            if equal >> number & 1 == 0 {
                break;
            }
            let child = self.examine(cpu, &children, number)?;
            if child.is_some() || number + 1 == count {
                return Ok(child);
            }
            equal &= equal - 1;
        }
        let mut parent = Some(parent);
        loop {
            if equal != 0 {
                return self.examine(cpu, &children, equal.trailing_zeros() as usize);
            }
            if !children.has_more {
                return Ok(None);
            }
            // The sibling descriptor comes after the children.
            let index = children.first + count;
            children = self.siblings(cpu, index, parent.take())?;
            count = children.characters.len();
            equal = children.characters.equal_to(next);
        }
    }

    /// Compares the additional characters of a child with the source. It returns `None`
    /// if they do not agree.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `children`: the group that contains the child.
    /// - `number`: the number of the child in the group, from zero.
    fn examine<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        children: &Children,
        number: usize,
    ) -> Result<Option<Child>, Trap> {
        self.examined += 1;
        if self.examined > MAXIMUM_CHILDREN {
            return Err(DATA_EXCEPTION);
        }
        let symbol = children.first + number;
        if !children.must_examine(number) {
            return Ok(Some(Child { symbol, entry: None }));
        }
        let entry = self.entry(cpu, symbol)?;
        let additional = entry.additional();
        if additional.len() > 0 {
            let start = self.length + 1;
            if self.call.position.source.length < (start + additional.len()) as u64 {
                return Ok(None);
            }
            if !additional.agree_with(self.call.read_source(cpu, start, additional.len())?) {
                return Ok(None);
            }
        }
        Ok(Some(Child { symbol, entry: Some(entry) }))
    }

    /// Reads an entry of the compression dictionary.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `symbol`: the number of the entry.
    #[inline(always)]
    fn entry<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        symbol: usize,
    ) -> Result<CompressionEntry, Trap> {
        CompressionEntry::decode(self.call.entry(cpu, self.call.dictionary, symbol)?)
    }

    /// Reads a sibling descriptor.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `index`: the index of the descriptor.
    /// - `parent`: the entry of the symbol, if this is its first sibling descriptor.
    fn siblings<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        index: usize,
        parent: Option<CompressionEntry>,
    ) -> Result<Children, Trap> {
        let call = &mut *self.call;
        let first = call.entry(cpu, call.dictionary, index)?;
        // The expansion dictionary comes after the compression dictionary.
        let second_dictionary = call.dictionary + (8 << call.symbol_bits);
        let format = call.siblings;
        format.decode(first, index, parent, || call.entry(cpu, second_dictionary, index))
    }
}
