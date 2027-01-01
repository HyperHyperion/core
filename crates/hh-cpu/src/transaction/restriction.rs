// SPDX-License-Identifier: QPL-1.0
// TRANSACT.C   (C) Copyright "Fish" (David B. Trout), 2017-2021
//              (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2021-2023
// TRANSACT.H   (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2020-2021
// Translated to Rust from transact.c and transact.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that a transaction cannot contain.

use crate::format::Instruction;

/// Tells in which transactions an instruction is permitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restriction {
    /// The instruction is permitted in all transactions.
    Permitted,
    /// It is not permitted in a constrained transaction.
    NotConstrained,
    /// It is permitted only if the program lets the transaction change access registers.
    AccessRegister,
    /// It is permitted only if the program lets the transaction use floating-point and
    /// vector registers.
    Float,
    /// It is not permitted in a constrained transaction. In other transactions, it is not
    /// permitted if one of these bits of control register 12 is on, because the CPU then
    /// makes a trace entry.
    Traced(u64),
    /// It is permitted in no transaction.
    Never,
}

/// The bit of control register 12 that makes a trace entry for each branch.
const BRANCH_TRACE: u64 = 1 << 63;
/// The bit of control register 12 that makes a trace entry for each change of the address
/// mode.
const MODE_TRACE: u64 = 1 << 62;

impl Restriction {
    /// Returns the restriction of an instruction. The result has no meaning if no feature
    /// contains the instruction.
    ///
    /// - `instruction`: the bytes of the instruction. For some instructions, the operands are
    ///   important.
    pub fn of(instruction: Instruction) -> Self {
        let has_second_register = instruction.byte(1) & 15 != 0;
        match instruction.byte(0) {
            0x01 => match instruction.byte(1) {
                0x02 | 0x0B => Self::NotConstrained,
                0x0A => Self::Float,
                // SAM24, SAM31 and SAM64
                0x0C..=0x0E => Self::Traced(MODE_TRACE),
                _ => Self::Never,
            },
            // BALR, BASR, BSM and BASSM make a trace entry only if they branch.
            0x05 | 0x0D if has_second_register => Self::Traced(BRANCH_TRACE),
            0x0B if has_second_register => Self::Traced(MODE_TRACE),
            0x0C if has_second_register => Self::Traced(BRANCH_TRACE | MODE_TRACE),
            // Branches with an address in registers, and loops.
            0x05..=0x07 | 0x0B..=0x0D | 0x45..=0x47 | 0x4D | 0x84..=0x87 => Self::NotConstrained,
            // Long operands, division, conversion, EX, MC, and operations that serialize.
            0x0E | 0x0F | 0x1D | 0x44 | 0x4E | 0x4F | 0x5D | 0x93 | 0xA8 | 0xA9 | 0xAF | 0xBA
            | 0xBB => Self::NotConstrained,
            0x20..=0x3F | 0x60 | 0x67..=0x70 | 0x78..=0x7F | 0xB3 | 0xE6 | 0xED => Self::Float,
            0x51 | 0x9A => Self::AccessRegister,
            // SVC, and the control instructions with an operation code of one byte.
            0x0A | 0x80 | 0x82 | 0x83 | 0x99 | 0xAC..=0xAE | 0xB1 | 0xB6 | 0xB7 => Self::Never,
            0xA7 => match instruction.byte(1) & 15 {
                0x4 => Self::of_branch(instruction.byte(1) >> 4, instruction),
                0x5..=0x7 => Self::NotConstrained,
                _ => Self::Permitted,
            },
            0xB2 => Self::of_b2(instruction.byte(1)),
            0xB9 => Self::of_b9(instruction.byte(1)),
            0xC0 => match instruction.byte(1) & 15 {
                0x4 => Self::of_branch(instruction.byte(1) >> 4, instruction),
                0x5 => Self::NotConstrained,
                _ => Self::Permitted,
            },
            // BPRP and BPP
            0xC5 | 0xC7 => Self::NotConstrained,
            // EXRL, PFDRL and BRCTH
            0xC6 if matches!(instruction.byte(1) & 15, 0x0 | 0x2) => Self::NotConstrained,
            0xCC if instruction.byte(1) & 15 == 0x6 => Self::NotConstrained,
            // MVCOS and CSST
            0xC8 if matches!(instruction.byte(1) & 15, 0x0 | 0x2) => Self::Never,
            0xC8 => Self::NotConstrained,
            // MVCK, MVCP, MVCS and PLO
            0xD9..=0xDB | 0xEE => Self::Never,
            0xE3 => Self::of_e3(instruction.byte(5)),
            0xE5 => match instruction.byte(1) {
                0x00..=0x07 | 0x0E | 0x0F => Self::Never,
                // MVCRL, TBEGIN and TBEGINC
                0x0A | 0x60 | 0x61 => Self::NotConstrained,
                _ => Self::Permitted,
            },
            // LCBB is a general instruction.
            0xE7 if instruction.byte(5) == 0x27 => Self::Permitted,
            0xE7 => Self::Float,
            0xEB => Self::of_eb(instruction.byte(5)),
            0xEC => match instruction.byte(5) {
                0x44 | 0x45 | 0xE4 | 0xE5 | 0xF6 | 0xF7 | 0xFC..=0xFF => Self::NotConstrained,
                // The mask is in byte 4 after two registers, and in byte 1 after one register.
                0x64 | 0x65 | 0x76 | 0x77 => Self::of_branch(instruction.byte(4) >> 4, instruction),
                0x7C..=0x7F => Self::of_branch(instruction.byte(1) & 15, instruction),
                _ => Self::Permitted,
            },
            // All other instructions with two storage operands.
            0xD0..=0xDF | 0xE1 | 0xE2 | 0xE8..=0xEA | 0xEF.. => Self::NotConstrained,
            _ => Self::Permitted,
        }
    }

    /// Returns the restriction of a relative branch. A constrained transaction can branch
    /// only forward, and only if the condition is possible.
    ///
    /// - `mask`: the mask of the condition.
    /// - `instruction`: the instruction. The distance starts in byte 2.
    fn of_branch(mask: u8, instruction: Instruction) -> Self {
        let distance = instruction.halfword(2) as i16;
        if mask == 0 || distance < 0 { Self::NotConstrained } else { Self::Permitted }
    }

    /// Returns the restriction of an instruction that starts with `B2`. Most of them are
    /// control instructions or I/O instructions.
    ///
    /// - `second`: byte 1 of the instruction.
    fn of_b2(second: u8) -> Self {
        match second {
            // IPM, EAR, MSR, TEND and NIAI
            0x22 | 0x4F | 0x52 | 0xF8 | 0xFA => Self::Permitted,
            // CPYA and SAR
            0x4D | 0x4E => Self::AccessRegister,
            // STCK, CFC, CKSM, MVST, CUSE, CLST, SRST, CMPSC, STCKE, STCKF, TRE, CU21, CU12,
            // ETND and TABORT
            0x05
            | 0x1A
            | 0x41
            | 0x55
            | 0x57
            | 0x5D
            | 0x5E
            | 0x63
            | 0x78
            | 0x7C
            | 0xA5..=0xA7
            | 0xEC
            | 0xFC => Self::NotConstrained,
            // DXR, SQDR, SQER, and the instructions for the floating-point-control register
            0x2D | 0x44 | 0x45 | 0x99 | 0x9C | 0x9D | 0xB8 | 0xB9 | 0xBD => Self::Float,
            _ => Self::Never,
        }
    }

    /// Returns the restriction of an instruction that starts with `B9`.
    ///
    /// - `second`: byte 1 of the instruction.
    fn of_b9(second: u8) -> Self {
        match second {
            // LURAG, EREGG, STURG, PCKMO, CSPG, RDP, IDTE, CRDTE, and the control instructions from
            // 9A to AF
            0x05 | 0x0E | 0x25 | 0x28 | 0x8A | 0x8B | 0x8E | 0x8F | 0x9A..=0xAF => Self::Never,
            // Division, BCTGR and EPSW
            0x0D | 0x1D | 0x87 | 0x97 | 0x46 | 0x8D => Self::NotConstrained,
            // The cryptographic instructions, SORTL and DFLTCC
            0x1E | 0x29..=0x2F | 0x38..=0x3F => Self::NotConstrained,
            // Conversions between decimal floating-point numbers and integers
            0x41..=0x43 | 0x49..=0x4B | 0x51..=0x53 | 0x59..=0x5B => Self::Float,
            // Translation and comparison of characters
            0x90..=0x93 | 0xB0..=0xB3 | 0xBD..=0xBF => Self::NotConstrained,
            _ => Self::Permitted,
        }
    }

    /// Returns the restriction of an instruction that starts with `E3`.
    ///
    /// - `last`: byte 5 of the instruction.
    fn of_e3(last: u8) -> Self {
        match last {
            // LRAG and LRAY
            0x03 | 0x13 => Self::Never,
            0x75 => Self::AccessRegister,
            // CVB and CVD, division, NTSTG, PFD, BCTG, BIC, STPQ and LPQ
            0x06 | 0x0E | 0x26 | 0x2E | 0x0D | 0x1D | 0x87 | 0x97 | 0x25 | 0x36 | 0x46 | 0x47
            | 0x8E | 0x8F => Self::NotConstrained,
            _ => Self::Permitted,
        }
    }

    /// Returns the restriction of an instruction that starts with `EB`.
    ///
    /// - `last`: byte 5 of the instruction.
    fn of_eb(last: u8) -> Self {
        match last {
            // TRACG, STCTG, LCTLG and the I/O instructions; LPSWEY and SQBS
            0x0F | 0x25 | 0x2F | 0x60..=0x62 | 0x71 | 0x8A => Self::Never,
            0x9A => Self::AccessRegister,
            // CSY, CSG, CDSY, CDSG, BXHG, BXLEG, ECAG, MVCLU, CLCLU and TP
            0x14 | 0x30 | 0x31 | 0x3E | 0x44 | 0x45 | 0x4C | 0x8E | 0x8F | 0xC0 => {
                Self::NotConstrained
            }
            // LAN to LAAL, and LANG to LAALG
            0xE4 | 0xE6..=0xE8 | 0xEA | 0xF4 | 0xF6..=0xF8 | 0xFA => Self::NotConstrained,
            _ => Self::Permitted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Examines the restriction of some instructions.
    ///
    /// - `expected`: the restriction.
    /// - `instructions`: the instructions, with zeros up to 6 bytes.
    fn all_have(expected: Restriction, instructions: &[u64]) {
        for &bits in instructions {
            let result = Restriction::of(Instruction(bits << 16));
            assert_eq!(result, expected, "{bits:012X}");
        }
    }

    #[test]
    fn operands_change_the_restriction() {
        // BRC 8,*+2; BRCL 8,*+2; CRJ 1,2,8,*+2; CIJ 1,8,*+2,0; BCR 0,0 has no branch
        let forward = [0xA784_0001_0000, 0xC084_0000_0001, 0xEC12_0001_8076, 0xEC18_0001_007E];
        all_have(Restriction::Permitted, &forward);
        // The same instructions with a mask of zero, and with a negative distance
        let other = [
            0xA704_0001_0000,
            0xC004_0000_0001,
            0xEC12_0001_0076,
            0xEC10_0001_007E,
            0xA784_FFFF_0000,
            0xC084_FFFF_FFFF,
            0xEC12_FFFF_8076,
            0xEC18_FFFF_007E,
        ];
        all_have(Restriction::NotConstrained, &other);
        // BALR 1,2; BALR 1,0
        all_have(Restriction::Traced(BRANCH_TRACE), &[0x0512_0000_0000]);
        all_have(Restriction::NotConstrained, &[0x0510_0000_0000]);
    }

    #[test]
    fn each_group_has_its_restriction() {
        // L; LG; LR; AGSI; MVHI; LOC; LCBB; TEND
        let permitted = [
            0x5810_0000_0000,
            0xE310_0000_0004,
            0x1812_0000_0000,
            0xEB01_0000_007A,
            0xE54C_0000_0000,
            0xEB12_0000_00F2,
            0xE710_0000_0027,
            0xB2F8_0000_0000,
        ];
        all_have(Restriction::Permitted, &permitted);
        // MVC; CS; LAA; DSGR; STCK; KM; AP; LPQ; TBEGIN; TABORT
        let not_constrained = [
            0xD200_0000_0000,
            0xBA12_0000_0000,
            0xEB12_0000_00F8,
            0xB90D_0024_0000,
            0xB205_0000_0000,
            0xB92E_0024_0000,
            0xFA00_0000_0000,
            0xE320_0000_008F,
            0xE560_0000_0000,
            0xB2FC_0000_0000,
        ];
        all_have(Restriction::NotConstrained, &not_constrained);
        // LD; ADBR; AD; VL; PFPO; CDFTR; LFPC
        let float = [
            0x6800_0000_0000,
            0xB31A_0002_0000,
            0x6A00_0000_0000,
            0xE700_0000_0006,
            0x010A_0000_0000,
            0xB951_0000_0000,
            0xB29D_0000_0000,
        ];
        all_have(Restriction::Float, &float);
        // SVC; PC; SSKE; ESEA; OLL; STCTG; PLO; STFLE; PPA; LRAG; MVCOS; PR; SSCH
        let never = [
            0x0A01_0000_0000,
            0xB218_0000_0000,
            0xB22B_0012_0000,
            0xB99D_0030_0000,
            0xE504_0000_0000,
            0xEB00_0000_0025,
            0xEE00_0000_0000,
            0xB2B0_0000_0000,
            0xB2E8_0000_0000,
            0xE310_0000_0003,
            0xC800_0000_0000,
            0x0101_0000_0000,
            0xB233_0000_0000,
        ];
        all_have(Restriction::Never, &never);
        // SAR; LAM; LAE
        let access = [0xB24E_0012_0000, 0x9A00_0000_0000, 0x5110_0000_0000];
        all_have(Restriction::AccessRegister, &access);
    }
}
