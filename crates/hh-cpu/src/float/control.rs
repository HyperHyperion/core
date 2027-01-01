// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The floating-point-control register (FPC).

use super::Rounding;
use crate::program::{ProgramCode, Trap};

/// An IEEE exception. The value is the bit in the mask byte and in the flag byte of the FPC
/// register. It is also the data-exception code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FloatException {
    /// The operation has no result.
    Invalid = 0x80,
    /// The program divides a number by zero.
    ZeroDivide = 0x40,
    /// The result is too large.
    Overflow = 0x20,
    /// The result is smaller than the smallest normal number.
    Underflow = 0x10,
    /// The CPU rounded the result.
    Inexact = 0x08,
    /// The exponent of a decimal result is not the preferred one.
    Quantum = 0x04,
}

/// The value of the floating-point-control register.
///
/// Byte 0 contains the masks, and byte 1 contains the flags. Byte 2 is the data-exception
/// code. Byte 3 contains the decimal and the binary rounding mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FloatControl(pub u32);

impl FloatControl {
    /// The bits of the binary rounding mode.
    pub const BINARY_ROUNDING: u32 = 7;
    /// The bits of the decimal rounding mode.
    const DECIMAL_ROUNDING: u32 = 0x70;
    /// The flags.
    const FLAGS: u32 = 0x00FF_0000;
    /// The bits that are always zero, when the CPU has the floating-point-extension facility.
    const RESERVED_WITH_EXTENSION: u32 = 0x0303_0088;
    /// The bits that are always zero, when the CPU does not have that facility.
    const RESERVED: u32 = 0x0707_008C;

    /// Examines a value that a program loads into the register.
    ///
    /// - `value`: the value.
    /// - `has_extension`: true if the CPU has the floating-point-extension facility.
    pub fn new(value: u32, has_extension: bool) -> Result<Self, Trap> {
        let reserved = if has_extension { Self::RESERVED_WITH_EXTENSION } else { Self::RESERVED };
        if value & reserved != 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        Self(value).with_binary_rounding(value & Self::BINARY_ROUNDING)
    }

    /// Changes the binary rounding mode.
    ///
    /// - `mode`: the mode, 0 to 7.
    pub fn with_binary_rounding(self, mode: u32) -> Result<Self, Trap> {
        match mode {
            4..=6 => Err(ProgramCode::SPECIFICATION.into()),
            _ => Ok(Self(self.0 & !Self::BINARY_ROUNDING | mode)),
        }
    }

    /// Returns the binary rounding method.
    #[inline(always)]
    pub fn binary_rounding(self) -> Rounding {
        match self.0 & Self::BINARY_ROUNDING {
            0 => Rounding::NearestEven,
            1 => Rounding::TowardZero,
            2 => Rounding::TowardPlus,
            3 => Rounding::TowardMinus,
            _ => Rounding::ForShorter,
        }
    }

    /// Changes the decimal rounding mode.
    ///
    /// - `mode`: the mode, 0 to 7.
    pub const fn with_decimal_rounding(self, mode: u32) -> Self {
        Self(self.0 & !Self::DECIMAL_ROUNDING | mode << 4)
    }

    /// Returns the decimal rounding method.
    #[inline(always)]
    pub const fn decimal_rounding(self) -> Rounding {
        Rounding::of_decimal_mode((self.0 >> 4) as u8 & 7)
    }

    /// Replaces the register at the end of a program that simulates an IEEE operation. The
    /// flags that are set stay set. If the new masks permit an interruption for one of these
    /// flags, the function returns it.
    ///
    /// - `new`: the new value of the register.
    pub fn replace_and_signal(&mut self, new: Self) -> Result<(), Trap> {
        use FloatException::{Inexact, Invalid, Overflow, Quantum, Underflow, ZeroDivide};

        /// The bits of the data-exception code that show a simulated exception.
        const SIMULATED: u8 = 3;
        let signals = *self;
        *self = Self(new.0 | signals.flags());
        // The first exception in this list has priority.
        let Some(exception) = [Invalid, ZeroDivide, Overflow, Underflow, Inexact, Quantum]
            .into_iter()
            .find(|&exception| signals.has_flag(exception) && new.traps(exception))
        else {
            return Ok(());
        };
        let has_loss = matches!(exception, Overflow | Underflow) && signals.has_flag(Inexact);
        let loss = if has_loss { Inexact as u8 } else { 0 };
        Err(Trap::data(exception as u8 | loss | SIMULATED))
    }

    /// Returns true if an exception causes a program interruption.
    ///
    /// - `exception`: the exception.
    #[inline(always)]
    pub const fn traps(self, exception: FloatException) -> bool {
        self.0 >> 24 & exception as u32 != 0
    }

    /// Returns true if the flag of an exception is set.
    ///
    /// - `exception`: the exception.
    #[inline(always)]
    pub const fn has_flag(self, exception: FloatException) -> bool {
        self.0 >> 16 & exception as u32 != 0
    }

    /// Returns the register without its flags.
    pub const fn without_flags(self) -> Self {
        Self(self.0 & !Self::FLAGS)
    }

    /// Returns only the flags.
    pub const fn flags(self) -> u32 {
        self.0 & Self::FLAGS
    }

    /// Sets the flag of an exception.
    ///
    /// - `exception`: the exception.
    #[inline(always)]
    pub fn set_flag(&mut self, exception: FloatException) {
        self.0 |= (exception as u32) << 16;
    }

    /// Sets the flag of an exception, or returns a trap if the mask permits it.
    ///
    /// - `exception`: the exception.
    #[inline(always)]
    pub fn signal(&mut self, exception: FloatException) -> Result<(), Trap> {
        if self.traps(exception) {
            return Err(Trap::data(exception as u8));
        }
        self.set_flag(exception);
        Ok(())
    }

    /// Puts the code of a data exception into the register.
    ///
    /// - `code`: the data-exception code.
    pub fn set_data_exception(&mut self, code: u8) {
        self.0 = self.0 & !0xFF00 | u32::from(code) << 8;
    }

    /// Returns true if the host CPU can calculate a result. This is correct if the CPU
    /// rounds to the nearest number, and if an inexact result changes nothing in this
    /// register.
    #[inline(always)]
    pub const fn permits_host_arithmetic(self) -> bool {
        const INEXACT: u32 = FloatException::Inexact as u32;
        const EXAMINED: u32 = INEXACT << 24 | INEXACT << 16 | FloatControl::BINARY_ROUNDING;
        self.0 & EXAMINED == INEXACT << 16
    }
}
