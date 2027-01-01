// SPDX-License-Identifier: QPL-1.0
// DAT.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// DAT.H        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from dat.c and dat.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Access-register translation: an access register contains a token that selects an
//! entry in an access list. The entry selects an address space.

use super::{Authority, Designation, Fault, Place, SpaceName};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::program::ProgramCode;

/// The token selects the access list of the primary address space. Otherwise, it
/// selects the access list of the program.
pub(crate) const PRIMARY_LIST: u32 = 0x0100_0000;

/// An entry of the ASN second table. It describes one address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecondTableEntry {
    /// The real address of the entry.
    pub address: u64,
    /// The contents.
    pub words: [u32; 16],
}

impl SecondTableEntry {
    /// Returns true if the entry is not valid.
    pub fn is_invalid(&self) -> bool {
        self.words[0] & 0x8000_0000 != 0
    }

    /// Returns the authorization index that programs in the address space have.
    pub fn authorization_index(&self) -> u16 {
        (self.words[1] >> 16) as u16
    }

    /// Returns the instance number.
    pub fn instance(&self) -> u32 {
        self.words[11]
    }
}

/// The saved result for one access register.
#[derive(Clone, Copy, Debug)]
struct Saved {
    /// The values that the result depends on: the token, the place of the access list,
    /// and the authorization index.
    source: (u32, u64, u16),
    designation: Designation,
}

/// The saved results of access-register translation in one CPU.
#[derive(Debug, Default)]
pub(crate) struct AccessListBuffer([Option<Saved>; 16]);

impl AccessListBuffer {
    /// Deletes all results.
    pub fn purge(&mut self) {
        self.0 = [None; 16];
    }
}

impl<A: Arch> Cpu<A> {
    /// Finds the designation of the address space that an access register selects.
    ///
    /// - `register`: the access register.
    /// - `token`: its contents. It does not select the primary or the secondary space.
    pub(super) fn access_list_designation(
        &mut self,
        register: Register,
        token: u32,
    ) -> Result<Designation, Fault> {
        let index = (self.control[8] >> 16) as u16;
        let source = (token, self.access_list_block(token), index);
        let saved = self.access_list.0[register.index()];
        if let Some(saved) = saved.filter(|saved| saved.source == source) {
            return Ok(saved.designation);
        }
        let (entry, is_fetch_only) = self.find_address_space(token, Some(index))?;
        let designation = Designation {
            bits: A::designation_of(&entry.words),
            name: SpaceName::AccessList,
            is_fetch_only,
        };
        self.access_list.0[register.index()] = Some(Saved { source, designation });
        Ok(designation)
    }

    /// Returns the real address of the control block with the access list.
    ///
    /// - `token`: selects the access list.
    fn access_list_block(&self, token: u32) -> u64 {
        self.control[if token & PRIMARY_LIST != 0 { 5 } else { 2 }] & 0x7FFF_FFC0
    }

    /// Finds the address space that a token selects. It returns the entry of the ASN
    /// second table, and true if the access list does not permit stores.
    ///
    /// - `token`: the access-list-entry token.
    /// - `authority`: the extended authorization index. Without it, the function does
    ///   not examine if the program is permitted to use the address space.
    pub fn find_address_space(
        &self,
        token: u32,
        authority: Option<u16>,
    ) -> Result<(SecondTableEntry, bool), Fault> {
        let fault = |code| Fault { code, place: Place::Space };
        if token & 0xFE00_0000 != 0 {
            return Err(fault(ProgramCode::ALET_SPECIFICATION));
        }
        let block = self.access_list_block(token);
        let list: u32 = self.table_entry(self.absolute(block) + 16)?;
        // The length of the list has units of eight entries.
        let number = token & 0xFFFF;
        if number >> 3 > list & 0x7F {
            return Err(fault(ProgramCode::ALEN_TRANSLATION));
        }
        let address = self.absolute(u64::from(list & 0x7FFF_FF80) + 16 * u64::from(number));
        let entry: [u32; 4] = self.table_words(address)?;
        if entry[0] & 0x8000_0000 != 0 {
            return Err(fault(ProgramCode::ALEN_TRANSLATION));
        }
        // The sequence number changes when the control program uses the entry again.
        if authority.is_some() && (entry[0] ^ token) & 0x00FF_0000 != 0 {
            return Err(fault(ProgramCode::ALE_SEQUENCE));
        }

        let address = u64::from(entry[2] & 0x7FFF_FFC0);
        let space = SecondTableEntry { address, words: self.table_words(self.absolute(address))? };
        if space.is_invalid() {
            return Err(fault(ProgramCode::ASTE_VALIDITY));
        }
        if space.words[5] != entry[3] {
            return Err(fault(ProgramCode::ASTE_SEQUENCE));
        }
        if let Some(index) = authority
            && entry[0] & 0x0100_0000 != 0
            && entry[0] as u16 != index
        {
            if A::has_reserved_bits(&space.words, self.control[0]) {
                return Err(ProgramCode::ASN_TRANSLATION_SPECIFICATION.into());
            }
            if !self.is_authorized(index, &space, Authority::Secondary)? {
                return Err(fault(ProgramCode::EXTENDED_AUTHORITY));
            }
        }
        Ok((space, entry[0] & 0x0200_0000 != 0))
    }

    /// Returns true if the authority table of an address space permits its use.
    ///
    /// - `index`: the authorization index of the program.
    /// - `space`: the address space.
    /// - `authority`: the type of use.
    pub fn is_authorized(
        &self,
        index: u16,
        space: &SecondTableEntry,
        authority: Authority,
    ) -> Result<bool, Fault> {
        // The table has two bits for each index. The length has units of four bytes.
        if u32::from(index & 0xFFF0) > space.words[1] & 0xFFF0 {
            return Ok(false);
        }
        let address = (space.words[0] & 0x7FFF_FFFC).wrapping_add(u32::from(index >> 2));
        let byte: u8 = self.table_entry(self.absolute(u64::from(address & 0x7FFF_FFFF)))?;
        Ok(byte << (2 * (index & 3)) & authority as u8 != 0)
    }

    /// Reads consecutive words of a table.
    ///
    /// - `COUNT`: the number of words.
    /// - `absolute`: the absolute address of the first word.
    pub(crate) fn table_words<const COUNT: usize>(
        &self,
        absolute: u64,
    ) -> Result<[u32; COUNT], Fault> {
        let mut words = [0; COUNT];
        for (word, address) in words.iter_mut().zip((absolute..).step_by(4)) {
            *word = self.table_entry(address)?;
        }
        Ok(words)
    }
}
