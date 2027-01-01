// SPDX-License-Identifier: QPL-1.0
// CMPSC_2012.C (C) Copyright "Fish" (David B. Trout), 2012-2019
//              (c) Bernard van der Helm, 2000-2012
// CMPSCGET.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// Translated to Rust from cmpsc_2012.c and cmpscget.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Expansion of symbols into characters.

use super::dictionary::ExpansionEntry;
use super::{Call, DATA_EXCEPTION, Output, PART};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::Trap;

/// The maximum number of entries for one symbol.
const MAXIMUM_ENTRIES: usize = 127;

impl Call {
    /// Expands symbols into the next part of the result. It returns the condition code if
    /// an operand ends.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `output`: the buffer for the part.
    pub(super) fn expand<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        output: &mut Output,
    ) -> Result<Option<u8>, Trap> {
        let mut written = 0;
        while written < PART {
            let bytes = self.symbol_bytes();
            if self.position.source.length < bytes {
                return Ok(Some(0));
            }
            if self.position.target.length == 0 {
                return Ok(Some(1));
            }
            let source = self.read_source(cpu, 0, bytes as usize)?;
            let symbol = source << self.position.bit >> (u64::BITS - self.symbol_bits);
            let Some(length) = self.expand_symbol(cpu, symbol as usize, &mut output[written..])?
            else {
                return Ok(Some(1));
            };
            written += length;
            self.position.target.skip(cpu, length as u64);
            let read = self.next_symbol();
            self.position.source.skip(cpu, read);
        }
        Ok(None)
    }

    /// Writes the characters of a symbol to a buffer, and returns their number. It returns
    /// `None` if the target does not have sufficient space.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `symbol`: the symbol.
    /// - `output`: the buffer for the characters, and for eight bytes after them.
    fn expand_symbol<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        symbol: usize,
        output: &mut [u8],
    ) -> Result<Option<usize>, Trap> {
        // The first symbols are the characters themselves.
        if let Ok(character) = u8::try_from(symbol) {
            output[0] = character;
            return Ok(Some(1));
        }
        // The entry of the symbol contains its last characters. Each entry before it
        // contains the preceding characters.
        let mut next = symbol;
        let mut length = None;
        // The eight bytes after the characters of the next entry.
        let mut following = 0;
        for _ in 0..MAXIMUM_ENTRIES {
            let entry = ExpansionEntry::decode(self.entry(cpu, self.dictionary, next)?)?;
            let (characters, offset) = match entry {
                ExpansionEntry::Complete { characters } => (characters, 0),
                ExpansionEntry::Partial { characters, offset, .. } => (characters, offset),
            };
            let end = offset + characters.len();
            let length = *length.get_or_insert(end);
            if length as u64 > self.position.target.length {
                return Ok(None);
            }
            following = characters.followed_by(following);
            output[offset..offset + 8].copy_from_slice(&following.to_le_bytes());
            let ExpansionEntry::Partial { preceding, .. } = entry else {
                return Ok(Some(length));
            };
            next = preceding;
        }
        Err(DATA_EXCEPTION)
    }
}
