// SPDX-License-Identifier: QPL-1.0
// ZVECTOR2.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The vector packed-decimal facility and its enhancements. A vector register contains one
//! number with 31 digits and a sign.

mod arithmetic;
mod convert;
mod hexadecimal;
mod inspect;
mod zoned;

use super::C;
use crate::arch::ZArch;
use crate::feature::Feature;
use crate::float::wide::Wide;
use crate::format::VectorRegister;
use crate::instruction_set::Installer;
use crate::packed::{LongPacked, MINUS, PLUS, Packed};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::vector::{Vector, VectorInstaller, require};

/// The first enhancement facility.
const ENHANCEMENTS_1: u16 = 152;
/// The third enhancement facility.
const ENHANCEMENTS_3: u16 = 199;

/// The sign that the CPU writes if the program wants a positive result.
const SECOND_PLUS: u8 = 0x0F;

/// The bit in a mask that makes the first source positive. The CPU does not examine its sign.
const POSITIVE_FIRST: u8 = 8;
/// The bit in a mask that makes the second source positive.
const POSITIVE_SECOND: u8 = 4;
/// The bit in a mask that makes the result positive.
const POSITIVE_RESULT: u8 = 2;
/// The bit in a mask that makes the instruction set the condition code.
const SET_CONDITION: u8 = 1;

/// The fields of an instruction that control its result.
#[derive(Clone, Copy, Debug)]
struct Control {
    /// The number of digits in the result. In some instructions, it is the number of digits
    /// in a shift.
    count: u32,
    /// True if an overflow does not cause an interruption.
    ignores_overflow: bool,
    /// The mask.
    mask: u8,
}

impl Control {
    /// Reads the fields. Incorrect bits cause a specification exception.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `immediate`: the immediate byte with the number of digits.
    /// - `mask`: the mask.
    #[inline(always)]
    fn new(cpu: &C, immediate: u8, mask: u8) -> Result<Self, Trap> {
        let ignores_overflow = immediate & 0x80 != 0;
        require(immediate & 0x60 == 0)?;
        require(!ignores_overflow || cpu.instructions().has_facility(ENHANCEMENTS_1))?;
        Ok(Self { count: u32::from(immediate & 0x1F), ignores_overflow, mask })
    }

    /// Does the function of [`new`](Self::new), but the number of digits must not be zero.
    ///
    /// - `cpu`, `immediate`, `mask`: see [`new`](Self::new).
    #[inline(always)]
    fn with_digits(cpu: &C, immediate: u8, mask: u8) -> Result<Self, Trap> {
        let control = Self::new(cpu, immediate, mask)?;
        require(control.count != 0)?;
        Ok(control)
    }

    /// Returns true if a bit of the mask is one.
    ///
    /// - `bit`: the bit.
    #[inline(always)]
    const fn has(self, bit: u8) -> bool {
        self.mask & bit != 0
    }

    /// Writes the last digits of a result to a register. Then it sets the condition code if
    /// the program wants that, and causes an interruption for an overflow.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register.
    /// - `number`: the result.
    /// - `condition`: changes the condition code of the result into the condition code of the
    ///   instruction.
    #[inline(always)]
    fn complete(
        self,
        cpu: &mut C,
        register: VectorRegister,
        number: LongPacked,
        condition: impl Fn(u8) -> u8,
    ) -> Result<(), Trap> {
        let (digits, overflow) = last_digits(number.digits, self.count);
        // Zero is always positive, also if other digits did not fit.
        let negative = number.negative && digits != 0 && !self.has(POSITIVE_RESULT);
        let sign = match (negative, self.has(POSITIVE_RESULT)) {
            (true, _) => MINUS,
            (false, false) => PLUS,
            (false, true) => SECOND_PLUS,
        };
        set_digits(cpu, register, digits, sign);
        let code = condition(condition_of(digits, negative, overflow));
        self.finish(cpu, code, overflow)
    }

    /// Sets the condition code if the program wants that, and causes an interruption for an
    /// overflow.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `condition`: the condition code.
    /// - `overflow`: true if the result does not have all digits.
    #[inline(always)]
    fn finish(self, cpu: &mut C, condition: u8, overflow: bool) -> Result<(), Trap> {
        if self.has(SET_CONDITION) {
            cpu.psw.condition = condition;
        }
        cpu.trap_if(
            overflow && !self.ignores_overflow,
            Psw::DECIMAL_OVERFLOW,
            ProgramCode::DECIMAL_OVERFLOW,
        )
    }
}

/// Returns the condition code that shows the sign of a result or an overflow.
///
/// - `digits`: the digits of the result.
/// - `negative`: true if the sign is minus.
/// - `overflow`: true if the result does not have all digits.
#[inline(always)]
const fn condition_of(digits: u128, negative: bool, overflow: bool) -> u8 {
    match (overflow, digits, negative) {
        (true, ..) => 3,
        (_, 0, _) => 0,
        (.., true) => 1,
        (.., false) => 2,
    }
}

/// Returns the last digits of a number. Also returns true if the other digits are not zero.
///
/// - `digits`: the digits, with four bits for each.
/// - `count`: the number of digits to return, 1 to 31.
#[inline(always)]
const fn last_digits(digits: Wide, count: u32) -> (u128, bool) {
    let mask = (1 << (4 * count)) - 1;
    (digits.low & mask, digits.high != 0 || digits.low & !mask != 0)
}

/// Writes a packed decimal number to a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `digits`: the digits, with four bits for each.
/// - `sign`: the sign.
#[inline(always)]
fn set_digits(cpu: &mut C, register: VectorRegister, digits: u128, sign: u8) {
    cpu.set_vector(register, Vector::from_bits(digits << 4 | u128::from(sign)));
}

/// Reads a packed decimal number from a register. A digit or a sign that is not valid causes a
/// data exception.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `positive`: true to ignore the sign, and to make the number positive.
#[inline(always)]
fn operand(cpu: &C, register: VectorRegister, positive: bool) -> Result<Packed, Trap> {
    let ignored = if positive { SECOND_PLUS } else { 0 };
    Packed::from_bits(cpu.vector(register).bits() | u128::from(ignored))
}

/// Makes a feature from its name, its facility, the features that it needs, and its functions
/// that add instructions.
macro_rules! feature {
    ($($(#[$doc:meta])* $name:ident $text:literal $facility:literal [$($required:literal),*]
        $install:expr;)*
    ) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        pub struct $name;

        impl Feature<ZArch> for $name {
            fn name(&self) -> &'static str {
                $text
            }

            fn facilities(&self) -> &'static [u16] {
                &[$facility]
            }

            fn requires(&self) -> &'static [&'static str] {
                &[$($required),*]
            }

            fn install(&self, set: &mut Installer<ZArch>) {
                let install: fn(&mut VectorInstaller<'_>) = $install;
                install(&mut VectorInstaller(set));
            }
        }
    )*};
}

feature! {
    /// The vector packed-decimal facility.
    VectorPackedDecimal "vector-packed-decimal" 134 ["vector", "decimal"] |set| {
        super::storage::install_rightmost(set);
        arithmetic::install(set);
        convert::install(set);
        inspect::install(set);
        zoned::install(set);
    };
    /// The first enhancement: a program can ignore an overflow. It has no instructions of its
    /// own.
    VectorPackedDecimalEnhancements1 "vector-packed-decimal-enhancements-1" 152
        ["vector-packed-decimal"] |_| {};
    /// The second enhancement: more instructions for zoned numbers and for hexadecimal
    /// floating-point numbers.
    VectorPackedDecimalEnhancements2 "vector-packed-decimal-enhancements-2" 192
        ["vector-packed-decimal-enhancements-1", "hexadecimal-float"] |set| {
        arithmetic::install_enhancements_2(set);
        inspect::install_enhancements_2(set);
        zoned::install_enhancements_2(set);
        hexadecimal::install(set);
    };
    /// The third enhancement: conversions of 128-bit integers, and more tests.
    VectorPackedDecimalEnhancements3 "vector-packed-decimal-enhancements-3" 199
        ["vector-packed-decimal-enhancements-2"] |set| {
        convert::install_enhancements_3(set);
        inspect::install_enhancements_3(set);
    };
}
