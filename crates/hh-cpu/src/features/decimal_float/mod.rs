// SPDX-License-Identifier: QPL-1.0
// DFP.C        (C) Copyright Roger Bowler, 2007-2012
//              (C) and others 2024
// Translated to Rust from dfp.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The decimal floating-point instructions.
//!
//! See [`decimal`](crate::float::decimal) for the arithmetic.

mod arithmetic;
mod convert;
mod digits;
mod inspect;

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::float::decimal::{Difference, Product, Quotient, RoundingOptions, Sum};
use crate::float::{FloatControl, Rounding};
use crate::format::{Register, Rre, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use crate::program::Trap;
use arithmetic::{add, multiply_or_divide, quantize, reround};
use convert::{from_integer, integer_part, lengthen, round, to_integer};
use digits::{
    Packed, Zoned, from_registers, from_storage, to_signed_registers, to_storage,
    to_unsigned_registers,
};
use inspect::{
    compare, compare_exponents, extract_exponent, extract_significance, insert_exponent,
    load_and_test, shift, test_class, test_group,
};

/// The floating-point-extension facility. It adds rounding methods and the quantum
/// exception.
const FLOAT_EXTENSION: u16 = 37;

/// The instructions of the first decimal floating-point facility.
#[derive(Clone, Copy, Debug)]
pub struct DecimalFloat;

impl Feature<ZArch> for DecimalFloat {
    fn name(&self) -> &'static str {
        "decimal-float"
    }

    fn facilities(&self) -> &'static [u16] {
        // The second facility shows that the instructions are fast.
        &[42, 43]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["binary-float", "float-register-transfer"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        // Arithmetic.
        set.add(Two(0xB3D0), "MDTR", multiply_or_divide::<u64, Product>);
        set.add(Two(0xB3D8), "MXTR", multiply_or_divide::<u128, Product>);
        set.add(Two(0xB3D1), "DDTR", multiply_or_divide::<u64, Quotient>);
        set.add(Two(0xB3D9), "DXTR", multiply_or_divide::<u128, Quotient>);
        set.add(Two(0xB3D2), "ADTR", add::<u64, Sum>);
        set.add(Two(0xB3DA), "AXTR", add::<u128, Sum>);
        set.add(Two(0xB3D3), "SDTR", add::<u64, Difference>);
        set.add(Two(0xB3DB), "SXTR", add::<u128, Difference>);
        set.add(Two(0xB3F5), "QADTR", quantize::<u64>);
        set.add(Two(0xB3FD), "QAXTR", quantize::<u128>);
        set.add(Two(0xB3F7), "RRDTR", reround::<u64>);
        set.add(Two(0xB3FF), "RRXTR", reround::<u128>);

        // Comparison, and the parts of a number.
        set.add(Two(0xB3E4), "CDTR", compare::<u64, false>);
        set.add(Two(0xB3EC), "CXTR", compare::<u128, false>);
        set.add(Two(0xB3E0), "KDTR", compare::<u64, true>);
        set.add(Two(0xB3E8), "KXTR", compare::<u128, true>);
        set.add(Two(0xB3F4), "CEDTR", compare_exponents::<u64>);
        set.add(Two(0xB3FC), "CEXTR", compare_exponents::<u128>);
        set.add(Two(0xB3D6), "LTDTR", load_and_test::<u64>);
        set.add(Two(0xB3DE), "LTXTR", load_and_test::<u128>);
        set.add(Two(0xB3E5), "EEDTR", extract_exponent::<u64>);
        set.add(Two(0xB3ED), "EEXTR", extract_exponent::<u128>);
        set.add(Two(0xB3E7), "ESDTR", extract_significance::<u64>);
        set.add(Two(0xB3EF), "ESXTR", extract_significance::<u128>);
        set.add(Two(0xB3F6), "IEDTR", insert_exponent::<u64>);
        set.add(Two(0xB3FE), "IEXTR", insert_exponent::<u128>);
        set.add(Six(0xED, 0x40), "SLDT", shift::<u64, true>);
        set.add(Six(0xED, 0x48), "SLXT", shift::<u128, true>);
        set.add(Six(0xED, 0x41), "SRDT", shift::<u64, false>);
        set.add(Six(0xED, 0x49), "SRXT", shift::<u128, false>);
        set.add(Six(0xED, 0x50), "TDCET", test_class::<u32>);
        set.add(Six(0xED, 0x54), "TDCDT", test_class::<u64>);
        set.add(Six(0xED, 0x58), "TDCXT", test_class::<u128>);
        set.add(Six(0xED, 0x51), "TDGET", test_group::<u32>);
        set.add(Six(0xED, 0x55), "TDGDT", test_group::<u64>);
        set.add(Six(0xED, 0x59), "TDGXT", test_group::<u128>);

        // Sizes and integers.
        set.add(Two(0xB3D4), "LDETR", lengthen::<u32, u64>);
        set.add(Two(0xB3DC), "LXDTR", lengthen::<u64, u128>);
        set.add(Two(0xB3D5), "LEDTR", round::<u64, u32>);
        set.add(Two(0xB3DD), "LDXTR", round::<u128, u64>);
        set.add(Two(0xB3D7), "FIDTR", integer_part::<u64>);
        set.add(Two(0xB3DF), "FIXTR", integer_part::<u128>);
        set.add(Two(0xB3F1), "CDGTR", from_integer::<i64, u64>);
        set.add(Two(0xB3F9), "CXGTR", from_integer::<i64, u128>);
        set.add(Two(0xB3E1), "CGDTR", to_integer::<u64, u64, true>);
        set.add(Two(0xB3E9), "CGXTR", to_integer::<u128, u64, true>);

        // Decimal digits in general registers.
        set.add(Two(0xB3F3), "CDSTR", from_registers::<u64, true>);
        set.add(Two(0xB3FB), "CXSTR", from_registers::<u128, true>);
        set.add(Two(0xB3F2), "CDUTR", from_registers::<u64, false>);
        set.add(Two(0xB3FA), "CXUTR", from_registers::<u128, false>);
        set.add(Two(0xB3E3), "CSDTR", to_signed_registers::<u64>);
        set.add(Two(0xB3EB), "CSXTR", to_signed_registers::<u128>);
        set.add(Two(0xB3E2), "CUDTR", to_unsigned_registers::<u64>);
        set.add(Two(0xB3EA), "CUXTR", to_unsigned_registers::<u128>);
    }
}

/// The instructions of the floating-point-extension facility for decimal numbers: integers of
/// 32 bits, and integers without a sign.
#[derive(Clone, Copy, Debug)]
pub struct DecimalFloatIntegers;

impl Feature<ZArch> for DecimalFloatIntegers {
    fn name(&self) -> &'static str {
        "decimal-float-integers"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["decimal-float", "float-extension"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB941), "CFDTR", to_integer::<u64, u32, true>);
        set.add(Two(0xB949), "CFXTR", to_integer::<u128, u32, true>);
        set.add(Two(0xB942), "CLGDTR", to_integer::<u64, u64, false>);
        set.add(Two(0xB94A), "CLGXTR", to_integer::<u128, u64, false>);
        set.add(Two(0xB943), "CLFDTR", to_integer::<u64, u32, false>);
        set.add(Two(0xB94B), "CLFXTR", to_integer::<u128, u32, false>);
        set.add(Two(0xB951), "CDFTR", from_integer::<i32, u64>);
        set.add(Two(0xB959), "CXFTR", from_integer::<i32, u128>);
        set.add(Two(0xB952), "CDLGTR", from_integer::<u64, u64>);
        set.add(Two(0xB95A), "CXLGTR", from_integer::<u64, u128>);
        set.add(Two(0xB953), "CDLFTR", from_integer::<u32, u64>);
        set.add(Two(0xB95B), "CXLFTR", from_integer::<u32, u128>);
    }
}

/// The DFP-zoned-conversion facility.
#[derive(Clone, Copy, Debug)]
pub struct DecimalFloatZoned;

impl Feature<ZArch> for DecimalFloatZoned {
    fn name(&self) -> &'static str {
        "decimal-float-zoned"
    }

    fn facilities(&self) -> &'static [u16] {
        &[48]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["decimal-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xED, 0xA8), "CZDT", to_storage::<u64, Zoned>);
        set.add(Six(0xED, 0xA9), "CZXT", to_storage::<u128, Zoned>);
        set.add(Six(0xED, 0xAA), "CDZT", from_storage::<u64, Zoned>);
        set.add(Six(0xED, 0xAB), "CXZT", from_storage::<u128, Zoned>);
    }
}

/// The DFP-packed-conversion facility.
#[derive(Clone, Copy, Debug)]
pub struct DecimalFloatPacked;

impl Feature<ZArch> for DecimalFloatPacked {
    fn name(&self) -> &'static str {
        "decimal-float-packed"
    }

    fn facilities(&self) -> &'static [u16] {
        &[80]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["decimal-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Six(0xED, 0xAC), "CPDT", to_storage::<u64, Packed>);
        set.add(Six(0xED, 0xAD), "CPXT", to_storage::<u128, Packed>);
        set.add(Six(0xED, 0xAE), "CDPT", from_storage::<u64, Packed>);
        set.add(Six(0xED, 0xAF), "CXPT", from_storage::<u128, Packed>);
    }
}

/// The floating-point-support-enhancement facilities: the decimal rounding mode, and the
/// simulation of IEEE exceptions. One facility bit is for these instructions and for the
/// features that this feature needs.
#[derive(Clone, Copy, Debug)]
pub struct FloatSupportEnhancement;

impl Feature<ZArch> for FloatSupportEnhancement {
    fn name(&self) -> &'static str {
        "float-support-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[41]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["decimal-float", "float-sign-handling", "float-register-transfer"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB2B9), "SRNMT", set_rounding_mode);
        set.add(Two(0xB2BD), "LFAS", load_and_signal);
        set.add(Two(0xB385), "SFASR", load_from_general_and_signal);
    }
}

/// Decodes the masks of an instruction that rounds.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `method`: the mask with the rounding method. Some of its values also select the quantum
///   exception.
/// - `exceptions`: the mask with one bit to ignore the inexact exception.
fn rounding_options(cpu: &Cpu<ZArch>, method: Register, exceptions: Register) -> RoundingOptions {
    let method = method.number();
    let has_extension = cpu.instructions().has_facility(FLOAT_EXTENSION);
    RoundingOptions {
        method: Rounding::of_decimal(method, cpu.float_control.decimal_rounding()),
        reports_inexact: !has_extension || exceptions.number() & 4 == 0,
        reports_quantum: has_extension && matches!(method, 1..=7),
    }
}

/// `SRNMT`: changes the decimal rounding mode. The low three bits of the address are the mode.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn set_rounding_mode(cpu: &mut Cpu<ZArch>, op: S) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    let mode = cpu.address(op.a2) as u32 & 7;
    cpu.float_control = cpu.float_control.with_decimal_rounding(mode);
    Ok(())
}

/// `LFAS`: loads the floating-point-control register from storage, and signals the
/// exceptions of the old flags.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn load_and_signal(cpu: &mut Cpu<ZArch>, op: S) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    let value = cpu.fetch(cpu.operand(op.a2))?;
    replace_and_signal(cpu, value)
}

/// `SFASR`: loads the floating-point-control register from a general register, and signals
/// the exceptions of the old flags.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The instruction does not use `r2`.
fn load_from_general_and_signal(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    replace_and_signal(cpu, cpu.register(op.r1))
}

/// Does the work of `LFAS` and `SFASR`.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `value`: the new value of the register.
fn replace_and_signal(cpu: &mut Cpu<ZArch>, value: u32) -> Result<(), Trap> {
    let has_extension = cpu.instructions().has_facility(FLOAT_EXTENSION);
    let new = FloatControl::new(value, has_extension)?;
    cpu.float_control.replace_and_signal(new)
}
