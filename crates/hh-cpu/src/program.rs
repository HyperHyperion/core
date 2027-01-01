// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Program exceptions.

/// A program interruption code.
///
/// Each feature can use a code that is not in the list of constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProgramCode(pub u16);

impl ProgramCode {
    /// The CPU does not have the instruction.
    pub const OPERATION: Self = Self(0x0001);
    /// The instruction is not permitted in the problem state.
    pub const PRIVILEGED_OPERATION: Self = Self(0x0002);
    /// The target of an execute instruction is an execute instruction.
    pub const EXECUTE: Self = Self(0x0003);
    /// The storage key, or a different protection, does not permit the access.
    pub const PROTECTION: Self = Self(0x0004);
    /// Main storage does not contain the address.
    pub const ADDRESSING: Self = Self(0x0005);
    /// An operand, an address or a PSW is not correct.
    pub const SPECIFICATION: Self = Self(0x0006);
    /// The data of a decimal or floating-point operand is not correct.
    pub const DATA: Self = Self(0x0007);
    /// The result of a signed binary operation does not fit.
    pub const FIXED_POINT_OVERFLOW: Self = Self(0x0008);
    /// A divisor is zero, or a quotient or a binary number does not fit.
    pub const FIXED_POINT_DIVIDE: Self = Self(0x0009);
    /// The segment table has no valid entry for the address.
    pub const SEGMENT_TRANSLATION: Self = Self(0x0010);
    /// The page table has no valid entry for the address.
    pub const PAGE_TRANSLATION: Self = Self(0x0011);
    /// A translation table or its designation is not correct.
    pub const TRANSLATION_SPECIFICATION: Self = Self(0x0012);
    /// The control registers do not permit the instruction.
    pub const SPECIAL_OPERATION: Self = Self(0x0013);
    /// An entry of the ASN tables is not correct.
    pub const ASN_TRANSLATION_SPECIFICATION: Self = Self(0x0017);
    /// The program changed to an address space for which the control program requested
    /// an interruption.
    pub const SPACE_SWITCH: Self = Self(0x001C);
    /// An access register contains a token that is not correct.
    pub const ALET_SPECIFICATION: Self = Self(0x0028);
    /// The access list has no valid entry for the token.
    pub const ALEN_TRANSLATION: Self = Self(0x0029);
    /// The sequence number in the token is not the same as in the access list.
    pub const ALE_SEQUENCE: Self = Self(0x002A);
    /// The address space of the access-list entry is not valid.
    pub const ASTE_VALIDITY: Self = Self(0x002B);
    /// The sequence number of the address space is not the same as in the access list.
    pub const ASTE_SEQUENCE: Self = Self(0x002C);
    /// The program is not permitted to use the access-list entry.
    pub const EXTENDED_AUTHORITY: Self = Self(0x002D);
    /// The address is too large for the first translation table.
    pub const ASCE_TYPE: Self = Self(0x0038);
    /// The region first table has no valid entry for the address. The codes of the region
    /// second table and the region third table follow.
    pub const REGION_FIRST_TRANSLATION: Self = Self(0x0039);
    /// A `MONITOR CALL` instruction has a class that the control program selected.
    pub const MONITOR_EVENT: Self = Self(0x0040);

    /// Returns true if the exception nullifies the instruction. The program old
    /// PSW then points to the instruction itself, and not to the next one.
    pub const fn nullifies(self) -> bool {
        matches!(
            self.0,
            // Segment and page translation, trace table, and vector operation.
            0x10 | 0x11 | 0x16 | 0x19
            // ASN, LX, EX, LFX, LSX, LSTE and authority exceptions.
            | 0x20..=0x27 | 0x2E
            // Access-register translation.
            | 0x29..=0x2D | 0x2F
            // Linkage stack.
            | 0x30..=0x34
            // ASCE type and region translation.
            | 0x38..=0x3B
        )
    }

    /// Returns true if the program interruption stores the virtual address that the CPU
    /// could not translate.
    pub const fn has_translation_address(self) -> bool {
        matches!(self.0, 0x10 | 0x11 | 0x38..=0x3B)
    }

    /// Returns true if the program interruption stores a number that identifies an
    /// address space or a program call, in a field of 32 bits.
    pub const fn has_space_number(self) -> bool {
        matches!(self.0, 0x1C | 0x20..=0x27 | 0x2E)
    }

    /// Returns true if the program interruption stores the number of the access register
    /// that the CPU used.
    pub const fn has_access_identification(self) -> bool {
        self.has_translation_address() || matches!(self.0, 0x29..=0x2D | 0x2F)
    }
}

/// The CPU cannot complete an instruction. The CPU changes this value into a
/// program interruption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trap {
    /// The program interruption code.
    pub code: ProgramCode,
    /// The data-exception code, for [`ProgramCode::DATA`].
    pub data: u8,
}

impl Trap {
    /// The data exception of an instruction that compares and then traps.
    pub const COMPARE_AND_TRAP: Self = Self { code: ProgramCode::DATA, data: 0xFF };
}

impl From<ProgramCode> for Trap {
    /// Makes a trap from a code.
    ///
    /// - `code`: the program interruption code.
    #[inline(always)]
    fn from(code: ProgramCode) -> Self {
        Self { code, data: 0 }
    }
}
