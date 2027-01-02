// SPDX-License-Identifier: QPL-1.0
// OPCODE.H     (C) Copyright Jan Jaeger, 2000-2012
//              (C) Copyright Roger Bowler, 2001-2012
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from opcode.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Floating-point registers, and the arithmetic of each floating-point format.
//!
//! A format has three sizes: short, long and extended. The types `u32`, `u64` and
//! `u128` hold the bits of a number of each size. An extended number is in two
//! registers, and the number of the second register is two more.

pub mod binary;
mod control;
pub mod decimal;
pub mod hexadecimal;
pub mod radix;
mod rounding;
pub mod wide;

pub use control::{FloatControl, FloatException};
pub use rounding::{Loss, Rounded, Rounding};

use crate::arch::{Arch, Cr0};
use crate::cpu::Cpu;
use crate::format::{Register, Rr, Rrd, Rx, Rxf};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// The bits of a short, long or extended floating-point number.
pub trait FloatSize: Copy + 'static {
    /// Examines that the program is permitted to use a register for a number of this
    /// size. A program can use registers 0, 2, 4 and 6 only, if the control program did
    /// not permit all of them.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register, or the first register of a pair.
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap>;

    /// Reads a number from a register, or from a pair of registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register, or the first register of the pair.
    fn read<A: Arch>(cpu: &Cpu<A>, register: Register) -> Self;

    /// Writes a number to a register, or to a pair of registers. A short number does not
    /// change the right half of the register.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register, or the first register of the pair.
    fn write<A: Arch>(self, cpu: &mut Cpu<A>, register: Register);

    /// Reads a number from storage.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `at`: the place of the number.
    fn fetch<A: Arch>(cpu: &mut Cpu<A>, at: Location) -> Result<Self, Trap>;
}

impl FloatSize for u32 {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        u64::require(cpu, register)
    }

    #[inline(always)]
    fn read<A: Arch>(cpu: &Cpu<A>, register: Register) -> Self {
        (cpu.float_register(register) >> 32) as Self
    }

    #[inline(always)]
    fn write<A: Arch>(self, cpu: &mut Cpu<A>, register: Register) {
        let right = cpu.float_register(register) & 0xFFFF_FFFF;
        cpu.set_float_register(register, u64::from(self) << 32 | right);
    }

    #[inline(always)]
    fn fetch<A: Arch>(cpu: &mut Cpu<A>, at: Location) -> Result<Self, Trap> {
        cpu.fetch(at)
    }
}

impl FloatSize for u64 {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        if register.number() & 9 == 0 || cpu.has_all_float_registers() {
            return Ok(());
        }
        Err(if A::HAS_ALL_FLOAT_REGISTERS {
            Trap::FLOAT_REGISTER
        } else {
            ProgramCode::SPECIFICATION.into()
        })
    }

    #[inline(always)]
    fn read<A: Arch>(cpu: &Cpu<A>, register: Register) -> Self {
        cpu.float_register(register)
    }

    #[inline(always)]
    fn write<A: Arch>(self, cpu: &mut Cpu<A>, register: Register) {
        cpu.set_float_register(register, self);
    }

    #[inline(always)]
    fn fetch<A: Arch>(cpu: &mut Cpu<A>, at: Location) -> Result<Self, Trap> {
        cpu.fetch(at)
    }
}

impl FloatSize for u128 {
    #[inline(always)]
    fn require<A: Arch>(cpu: &Cpu<A>, register: Register) -> Result<(), Trap> {
        require_pair(register)?;
        u64::require(cpu, register)
    }

    #[inline(always)]
    fn read<A: Arch>(cpu: &Cpu<A>, register: Register) -> Self {
        let [high, low] = [register, second_of_pair(register)].map(|r| cpu.float_register(r));
        Self::from(high) << 64 | Self::from(low)
    }

    #[inline(always)]
    fn write<A: Arch>(self, cpu: &mut Cpu<A>, register: Register) {
        cpu.set_float_register(register, (self >> 64) as u64);
        cpu.set_float_register(second_of_pair(register), self as u64);
    }

    fn fetch<A: Arch>(cpu: &mut Cpu<A>, at: Location) -> Result<Self, Trap> {
        let mut bytes = [0; 16];
        cpu.fetch_bytes(at, &mut bytes)?;
        Ok(Self::from_be_bytes(bytes))
    }
}

/// Examines that a register is the first register of a pair: 0, 1, 4, 5, 8, 9, 12 or 13.
///
/// - `register`: the register.
#[inline(always)]
pub fn require_pair(register: Register) -> Result<(), Trap> {
    if register.number() & 2 == 0 { Ok(()) } else { Err(ProgramCode::SPECIFICATION.into()) }
}

/// Returns the second register of a pair.
///
/// - `first`: the first register.
#[inline(always)]
pub const fn second_of_pair(first: Register) -> Register {
    Register::new(first.number() | 2)
}

impl<A: Arch> Cpu<A> {
    /// Reads a floating-point register.
    ///
    /// - `register`: the register.
    #[inline(always)]
    pub fn float_register(&self, register: Register) -> u64 {
        self.vector[register.index()].element(0)
    }

    /// Writes a floating-point register. The right half of the vector register does not
    /// change.
    ///
    /// - `register`: the register.
    /// - `value`: the new value.
    #[inline(always)]
    pub fn set_float_register(&mut self, register: Register, value: u64) {
        let vector = &mut self.vector[register.index()];
        *vector = vector.with_element(0, value);
    }

    /// Returns true if the program can use all 16 floating-point registers.
    #[inline(always)]
    pub fn has_all_float_registers(&self) -> bool {
        A::HAS_ALL_FLOAT_REGISTERS
            && self.control[0] & self.permitted_controls & Cr0::ALL_FLOAT_REGISTERS != 0
    }

    /// Examines that the program is permitted to use binary floating-point instructions.
    #[inline(always)]
    pub fn require_binary_float(&self) -> Result<(), Trap> {
        if self.has_all_float_registers() { Ok(()) } else { Err(Trap::BINARY_FLOAT) }
    }

    /// Examines that the program is permitted to use decimal floating-point instructions.
    #[inline(always)]
    pub fn require_decimal_float(&self) -> Result<(), Trap> {
        if self.has_all_float_registers() { Ok(()) } else { Err(Trap::DECIMAL_FLOAT) }
    }
}

/// A format with a floating-point register, and a second operand in a register or in
/// storage. Thus one handler can execute `ADR` and `AD`.
pub trait FloatOperands: crate::format::Format {
    /// Returns the register of the first operand.
    fn first(&self) -> Register;

    /// Returns the second operand.
    ///
    /// - `F`: the size of the operand.
    /// - `cpu`: the CPU that executes the instruction.
    fn second<A: Arch, F: FloatSize>(&self, cpu: &mut Cpu<A>) -> Result<F, Trap>;
}

/// A format with a third operand, which is in a register.
pub trait ThreeFloatOperands: FloatOperands {
    /// Returns the register of the third operand.
    fn third(&self) -> Register;
}

/// Implements [`FloatOperands`].
macro_rules! float_operands {
    ($($format:ident $(<$parameter:ident>)?, |$op:ident, $cpu:ident| $second:expr;)*) => {$(
        impl $(<const $parameter: bool>)? FloatOperands for $format $(<$parameter>)? {
            #[inline(always)]
            fn first(&self) -> Register {
                self.r1
            }

            #[inline(always)]
            fn second<A: Arch, F: FloatSize>(&self, $cpu: &mut Cpu<A>) -> Result<F, Trap> {
                let $op = self;
                $second
            }
        }
    )*};
}

/// Reads an operand from a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
#[inline(always)]
pub fn read_checked<A: Arch, F: FloatSize>(cpu: &Cpu<A>, register: Register) -> Result<F, Trap> {
    F::require(cpu, register)?;
    Ok(F::read(cpu, register))
}

float_operands! {
    Rr<EXTENDED>, |op, cpu| read_checked(cpu, op.r2);
    Rrd, |op, cpu| read_checked(cpu, op.r2);
    Rx<LONG>, |op, cpu| F::fetch(cpu, cpu.operand(op.a2));
    Rxf, |op, cpu| F::fetch(cpu, cpu.operand(op.a2));
}

impl ThreeFloatOperands for Rrd {
    #[inline(always)]
    fn third(&self) -> Register {
        self.r3
    }
}

impl ThreeFloatOperands for Rxf {
    #[inline(always)]
    fn third(&self) -> Register {
        self.r3
    }
}
