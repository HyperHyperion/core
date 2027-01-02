// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// HSCUTL.C     (C) Copyright Ivan Warren & Others, 2003-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2011-2024
// Translated to Rust from cpu.c and hscutl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The program status word.
//!
//! A guest can load a PSW that is not valid. The CPU then stores that PSW again
//! as the program old PSW. Thus [`Psw`] also keeps the bits that must be zero.

use crate::arch::Arch;

/// The size of guest addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressMode {
    /// 24-bit addresses.
    Bits24,
    /// 31-bit addresses.
    Bits31,
    /// 64-bit addresses.
    Bits64,
}

impl AddressMode {
    /// Returns the address bits that the CPU uses.
    pub const fn mask(self) -> u64 {
        match self {
            Self::Bits24 => 0x00FF_FFFF,
            Self::Bits31 => 0x7FFF_FFFF,
            Self::Bits64 => u64::MAX,
        }
    }

    /// Returns true for the 64-bit address mode.
    #[inline(always)]
    pub const fn is_64_bit(self) -> bool {
        matches!(self, Self::Bits64)
    }
}

/// The program status word, divided into its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Psw {
    /// PSW bits 0-7: PER, DAT, and the I/O and external masks.
    pub system_mask: u8,
    /// The access key, in the high four bits of the byte.
    pub key: u8,
    /// PSW bits 12-15, in the low four bits. See the constants.
    pub state: u8,
    /// PSW bits 16-17, the address-space control, in the high two bits.
    pub space: u8,
    /// The condition code, 0 to 3.
    pub condition: u8,
    /// The program mask, in the low four bits.
    pub program_mask: u8,
    /// The instruction address.
    pub address: u64,
    /// The mask for the address mode. It is always equal to `mode().mask()`.
    pub(crate) address_mask: u64,
    /// The extended-addressing bit, z/Architecture only.
    pub(crate) extended: bool,
    /// The basic-addressing bit.
    pub(crate) basic: bool,
    /// The bits of byte 3 that must be zero.
    pub(crate) zero_byte: u8,
    /// The bits of the second word that must be zero, z/Architecture only.
    pub(crate) zero_word: u32,
    /// The interruption code. Only a BC-mode PSW contains it.
    pub(crate) interruption_code: u16,
}

/// The PSW does not obey the rules of the architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPsw;

impl Psw {
    /// The system-mask bit that permits input/output interruptions.
    pub const INPUT_OUTPUT: u8 = 0x02;
    /// The DAT bit in the system mask.
    pub const DAT: u8 = 0x04;
    /// The value of [`Psw::space`] for the primary-space mode.
    pub const PRIMARY_SPACE_MODE: u8 = 0x00;
    /// The value of [`Psw::space`] for the access-register mode.
    pub const ACCESS_REGISTER_MODE: u8 = 0x40;
    /// The value of [`Psw::space`] for the secondary-space mode.
    pub const SECONDARY_SPACE_MODE: u8 = 0x80;
    /// The value of [`Psw::space`] for the home-space mode.
    pub const HOME_SPACE_MODE: u8 = 0xC0;
    /// The EC-mode bit in the state. In z/Architecture it must be zero.
    pub const EXTENDED_CONTROL: u8 = 0x08;
    /// The machine-check mask in the state.
    pub const MACHINE_CHECK: u8 = 0x04;
    /// The wait bit in the state.
    pub const WAIT: u8 = 0x02;
    /// The problem-state bit in the state.
    pub const PROBLEM: u8 = 0x01;
    /// The fixed-point-overflow bit in the program mask.
    pub const FIXED_POINT_OVERFLOW: u8 = 0x08;
    /// The decimal-overflow bit in the program mask.
    pub const DECIMAL_OVERFLOW: u8 = 0x04;
    /// The exponent-underflow bit in the program mask.
    pub const EXPONENT_UNDERFLOW: u8 = 0x02;
    /// The significance bit in the program mask.
    pub const SIGNIFICANCE: u8 = 0x01;

    /// Returns a PSW that contains zeros.
    pub const fn zero() -> Self {
        Self {
            system_mask: 0,
            key: 0,
            state: 0,
            space: 0,
            condition: 0,
            program_mask: 0,
            address: 0,
            address_mask: AddressMode::Bits24.mask(),
            extended: false,
            basic: false,
            zero_byte: 0,
            zero_word: 0,
            interruption_code: 0,
        }
    }

    /// Returns the address mode.
    pub const fn mode(&self) -> AddressMode {
        match (self.extended, self.basic) {
            (true, _) => AddressMode::Bits64,
            (false, true) => AddressMode::Bits31,
            (false, false) => AddressMode::Bits24,
        }
    }

    /// Changes the address mode.
    ///
    /// - `mode`: the new mode.
    pub(crate) fn set_mode(&mut self, mode: AddressMode) {
        self.extended = mode == AddressMode::Bits64;
        self.basic = mode != AddressMode::Bits24;
        self.address_mask = mode.mask();
    }

    /// Changes the address mode, and the address of the next instruction.
    ///
    /// - `address`: the address. See [`Cpu::branch_and_set_mode`](crate::Cpu).
    pub(crate) fn set_target<A: Arch>(&mut self, address: u64) {
        let mode = if A::PSW_SIZE == 16 && address & 1 != 0 {
            AddressMode::Bits64
        } else if A::HAS_31_BIT_MODE && address & 0x8000_0000 != 0 {
            AddressMode::Bits31
        } else {
            AddressMode::Bits24
        };
        self.set_mode(mode);
        // The mode bit is not part of the address.
        let address = if mode == AddressMode::Bits64 { address ^ 1 } else { address };
        self.address = address & self.address_mask;
    }

    /// Returns true if the PSW has all bits of `bits` in its state.
    ///
    /// - `bits`: a constant such as [`Psw::WAIT`].
    #[inline(always)]
    pub const fn has_state(&self, bits: u8) -> bool {
        self.state & bits == bits
    }

    /// Returns the bits that select the address space and the access key of each operand that
    /// does not use an access register. If two PSWs have the same bits, the same rules apply to
    /// their operands.
    #[inline(always)]
    pub(crate) const fn access_rules(&self) -> u32 {
        /// The other bits do not matter. They can change frequently.
        const MASK: [u8; 4] = [Psw::DAT, 0xF0, Psw::EXTENDED_CONTROL, 0xC0];
        let bits = u32::from_ne_bytes([self.system_mask, self.key, self.state, self.space]);
        bits & u32::from_ne_bytes(MASK)
    }

    /// Reads the two bytes that all PSW formats have in common.
    ///
    /// - `bytes`: the PSW in storage format.
    fn common(bytes: &[u8]) -> Self {
        Self { system_mask: bytes[0], key: bytes[1] & 0xF0, state: bytes[1] & 0x0F, ..Self::zero() }
    }

    /// Reads the fields that the EC-mode, ESA/390 and z/Architecture formats
    /// have in common: bytes 0 to 2 and the basic-addressing bit.
    ///
    /// - `bytes`: the PSW in storage format.
    fn extended_control(bytes: &[u8]) -> Self {
        Self {
            space: bytes[2] & 0xC0,
            condition: bytes[2] >> 4 & 3,
            program_mask: bytes[2] & 0x0F,
            basic: bytes[4] & 0x80 != 0,
            ..Self::common(bytes)
        }
    }

    /// Calculates the address mask again, after a change of the address mode.
    fn with_mask(mut self) -> Self {
        self.address_mask = self.mode().mask();
        self
    }

    /// Returns true if the address has no more bits than the address mode.
    pub(crate) fn address_fits(&self) -> bool {
        self.address & !self.address_mask == 0
    }

    /// Reads a BC-mode PSW of S/370. All BC-mode PSWs are valid.
    ///
    /// - `bytes`: the PSW in storage format.
    pub(crate) fn from_basic_control(bytes: &[u8; 8]) -> Self {
        Self {
            interruption_code: u16::from_be_bytes([bytes[2], bytes[3]]),
            condition: bytes[4] >> 4 & 3,
            program_mask: bytes[4] & 0x0F,
            address: u32::from_be_bytes([0, bytes[5], bytes[6], bytes[7]]).into(),
            ..Self::common(bytes)
        }
    }

    /// Reads an 8-byte PSW that is not in BC mode. The result contains the PSW
    /// also if it is not valid.
    ///
    /// - `bytes`: the PSW in storage format.
    /// - `spaces`: the address-space control bits that the architecture permits.
    /// - `bimodal`: true if the architecture has 31-bit addresses.
    pub(crate) fn from_8_bytes(
        bytes: &[u8; 8],
        spaces: u8,
        bimodal: bool,
    ) -> (Self, Result<(), InvalidPsw>) {
        let word = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let psw = Self {
            zero_byte: bytes[3],
            address: (word & 0x7FFF_FFFF).into(),
            ..Self::extended_control(bytes)
        }
        .with_mask();
        let valid = psw.system_mask & 0xB8 == 0
            && psw.zero_byte == 0
            && psw.has_state(Self::EXTENDED_CONTROL)
            && psw.space & !spaces == 0
            && (bimodal || !psw.basic)
            && psw.address_fits();
        (psw, if valid { Ok(()) } else { Err(InvalidPsw) })
    }

    /// Reads a 16-byte PSW of z/Architecture. The result contains the PSW also
    /// if it is not valid.
    ///
    /// - `bytes`: the PSW in storage format.
    pub(crate) fn from_16_bytes(bytes: &[u8; 16]) -> (Self, Result<(), InvalidPsw>) {
        let (_, address) = bytes.split_last_chunk().expect("the PSW has 16 bytes");
        let psw = Self {
            extended: bytes[3] & 1 != 0,
            zero_byte: bytes[3] & 0xFE,
            zero_word: u32::from_be_bytes([bytes[4] & 0x7F, bytes[5], bytes[6], bytes[7]]),
            address: u64::from_be_bytes(*address),
            ..Self::extended_control(bytes)
        }
        .with_mask();
        let valid = psw.system_mask & 0xB8 == 0
            && !psw.has_state(Self::EXTENDED_CONTROL)
            && psw.zero_byte == 0
            && psw.zero_word == 0
            && (psw.basic || !psw.extended)
            && psw.address_fits();
        (psw, if valid { Ok(()) } else { Err(InvalidPsw) })
    }

    /// Changes a PSW in the 8-byte format into the 16-byte format.
    ///
    /// - `bytes`: the PSW in storage format.
    pub(crate) fn lengthen(bytes: &[u8; 8]) -> [u8; 16] {
        let [b0, b1, b2, b3, rest @ ..] = *bytes;
        let word = u32::from_be_bytes(rest);
        let first = [b0, b1 & !Self::EXTENDED_CONTROL, b2, b3];
        let first = join::<4, 8>(first, (word & 0x8000_0000).to_be_bytes());
        join(first, u64::from(word & 0x7FFF_FFFF).to_be_bytes())
    }

    /// Changes a PSW in the 16-byte format into the 8-byte format. The high part of the
    /// address is lost.
    ///
    /// - `bytes`: the PSW in storage format.
    pub(crate) fn shorten(bytes: &[u8; 16]) -> [u8; 8] {
        let mut short = [0; 8];
        short[..4].copy_from_slice(&bytes[..4]);
        short[4..].copy_from_slice(&bytes[12..]);
        short[1] |= Self::EXTENDED_CONTROL;
        short[4] = short[4] & 0x7F | bytes[4] & 0x80;
        short
    }

    /// Reads the 8-byte PSW that LOAD PSW uses in z/Architecture. It has the
    /// ESA/390 format, and bit 31 can select 64-bit addresses.
    ///
    /// - `bytes`: the PSW in storage format.
    pub(crate) fn from_short(bytes: &[u8; 8]) -> (Self, Result<(), InvalidPsw>) {
        let mut esa390 = *bytes;
        esa390[3] &= 0xFE;
        let (mut psw, valid) = Self::from_8_bytes(&esa390, 0xC0, true);
        psw.state &= !Self::EXTENDED_CONTROL;
        psw.extended = bytes[3] & 1 != 0;
        let valid = if psw.extended && !psw.basic { Err(InvalidPsw) } else { valid };
        (psw.with_mask(), valid)
    }

    /// Returns bytes 0 to 3 of each format, except the BC-mode format.
    fn first_word(&self) -> [u8; 4] {
        [
            self.system_mask,
            self.key | self.state,
            self.space | self.condition << 4 | self.program_mask,
            self.zero_byte | u8::from(self.extended),
        ]
    }

    /// Returns the PSW in the BC-mode format.
    ///
    /// - `length`: the length of the last instruction, in bytes.
    pub(crate) fn to_basic_control(self, length: u8) -> [u8; 8] {
        let code = self.interruption_code.to_be_bytes();
        let address = (self.address as u32).to_be_bytes();
        let conditions = length >> 1 << 6 | self.condition << 4 | self.program_mask;
        [
            self.system_mask,
            self.key | self.state,
            code[0],
            code[1],
            conditions,
            address[1],
            address[2],
            address[3],
        ]
    }

    /// Returns the PSW in the EC-mode or ESA/390 format.
    pub(crate) fn to_8_bytes(self) -> [u8; 8] {
        let address = self.address as u32 | u32::from(self.basic) << 31;
        join(self.first_word(), address.to_be_bytes())
    }

    /// Returns the PSW in the z/Architecture format.
    pub(crate) fn to_16_bytes(self) -> [u8; 16] {
        let second = self.zero_word | u32::from(self.basic) << 31;
        join(join::<4, 8>(self.first_word(), second.to_be_bytes()), self.address.to_be_bytes())
    }
}

/// Joins two arrays of the same size.
///
/// - `first`: the first half of the result.
/// - `second`: the second half of the result.
fn join<const HALF: usize, const ALL: usize>(first: [u8; HALF], second: [u8; HALF]) -> [u8; ALL] {
    const { assert!(HALF * 2 == ALL) };
    let mut all = [0; ALL];
    all[..HALF].copy_from_slice(&first);
    all[HALF..].copy_from_slice(&second);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a 16-byte PSW from its two doublewords.
    fn wide(first: u64, second: u64) -> [u8; 16] {
        (u128::from(first) << 64 | u128::from(second)).to_be_bytes()
    }

    #[test]
    fn z_architecture_rules() {
        let valid = [
            (0x0000_0001_8000_0000, u64::MAX),
            (0x0706_3000_8000_0000, 0x7FFF_FFFF),
            (0x0001_0000_0000_0000, 0x00FF_FFFF),
        ];
        for (first, second) in valid {
            let bytes = wide(first, second);
            let (psw, result) = Psw::from_16_bytes(&bytes);
            assert_eq!(result, Ok(()), "{first:016X}");
            assert_eq!(psw.to_16_bytes(), bytes);
        }
        let invalid = [
            (0x8000_0001_8000_0000, 0),           // Bit 0.
            (0x0008_0001_8000_0000, 0),           // Bit 12.
            (0x0000_0080_0000_0000, 0),           // Bit 24.
            (0x0000_0000_0000_0001, 0),           // Bit 63.
            (0x0000_0001_0000_0000, 0),           // EA without BA.
            (0x0000_0000_0000_0000, 0x0100_0000), // The address is too large.
            (0x0000_0000_8000_0000, 0x8000_0000),
        ];
        for (first, second) in invalid {
            let bytes = wide(first, second);
            let (psw, result) = Psw::from_16_bytes(&bytes);
            assert_eq!(result, Err(InvalidPsw), "{first:016X}");
            // The CPU must be able to store the PSW again without a change.
            assert_eq!(psw.to_16_bytes(), bytes);
        }
    }

    #[test]
    fn esa390_and_s370_rules() {
        let check = |bits: u64, spaces, bimodal| {
            let bytes = bits.to_be_bytes();
            let (psw, result) = Psw::from_8_bytes(&bytes, spaces, bimodal);
            assert_eq!(psw.to_8_bytes(), bytes);
            result.is_ok()
        };
        assert!(check(0x070C_0000_8000_1000, 0xC0, true));
        assert!(!check(0x070C_0000_8000_1000, 0x80, false));
        assert!(!check(0x0708_4000_0000_1000, 0x80, false));
        assert!(!check(0x0700_0000_0000_1000, 0xC0, true));
        assert!(!check(0x0008_00FF_0000_1000, 0xC0, true));
        assert!(!check(0x0008_0000_0100_0000, 0xC0, true));
    }

    #[test]
    fn basic_control_holds_code_and_length() {
        let psw = Psw::from_basic_control(&[0xFF, 0x15, 0, 0x0A, 0xE7, 1, 2, 3]);
        assert_eq!((psw.condition, psw.program_mask, psw.address), (2, 7, 0x01_0203));
        assert_eq!(psw.to_basic_control(6), [0xFF, 0x15, 0, 0x0A, 0xE7, 1, 2, 3]);
        assert_eq!(psw.to_basic_control(0)[4], 0x27);
    }

    #[test]
    fn short_psw_of_z_architecture() {
        let (psw, result) = Psw::from_short(&0x0008_0001_8000_1000u64.to_be_bytes());
        assert_eq!((result, psw.mode(), psw.state), (Ok(()), AddressMode::Bits64, 0));
        assert!(Psw::from_short(&0x0008_0001_0000_1000u64.to_be_bytes()).1.is_err());
        assert!(Psw::from_short(&0x0000_0001_8000_1000u64.to_be_bytes()).1.is_err());
    }
}
