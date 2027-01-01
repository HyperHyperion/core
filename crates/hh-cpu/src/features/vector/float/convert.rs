// SPDX-License-Identifier: QPL-1.0
// ZVECTOR3.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Copyright (c) 2001-2009 Willem Konynenberg <wfk@xos.nl>
// Translated to Rust from zvector3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that change the size of the numbers in vectors, or convert integers.

use super::{C, SINGLE, VectorFloat, is_single, set_elements};
use crate::float::binary::{BinaryFloat, Number, RoundingOptions};
use crate::float::{FloatControl, Rounding};
use crate::format::VrrA;
use crate::program::Trap;
use crate::vector::{Element, Narrow, require, with_element};

/// Decodes the masks of an instruction that rounds. Returns true if the instruction uses only
/// element 0, and the rounding method.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Bit 0 of `m4` selects element 0. Bit 1 is one to ignore the inexact
///   exception. `m5` is the rounding method.
fn rounding_options(cpu: &C, op: VrrA) -> Result<(bool, RoundingOptions), Trap> {
    /// The bit in `m4` to ignore the inexact exception.
    const IGNORES_INEXACT: u8 = 4;
    let mask = op.m4.number();
    require(mask & !(SINGLE | IGNORES_INEXACT) == 0)?;
    let current = cpu.float_control.binary_rounding();
    let options = RoundingOptions {
        method: Rounding::of_binary(op.m5.number(), current, true)?,
        reports_inexact: mask & IGNORES_INEXACT == 0,
    };
    Ok((mask & SINGLE != 0, options))
}

/// `VCGD`, `VCSFP`, `VCLGD`, `VCLFP`: converts numbers to integers of the same size.
///
/// See [`Number::to_integer`] for the result if the integer does not fit.
///
/// - `SIGNED`: true if the integers have a sign.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn to_integer<const SIGNED: bool>(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let (single, options) = rounding_options(cpu, op)?;
    let source = cpu.vector(op.v2);
    with_element!(cpu, op.m3.number(), [u64; 148: u32], E => {
        set_elements::<E>(cpu, op.v1, single, 1, |control, index| {
            let number = E::number(source, index);
            let result = number.to_integer(control, options, E::BITS, SIGNED)?;
            result.end?;
            Ok(result.bits as E)
        })
    })
}

/// `VCDG`, `VCFPS`, `VCDLG`, `VCFPL`: converts integers to numbers of the same size.
///
/// - `SIGNED`: true if the integers have a sign.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn from_integer<const SIGNED: bool>(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let (single, options) = rounding_options(cpu, op)?;
    let source = cpu.vector(op.v2);
    with_element!(cpu, op.m3.number(), [u64; 148: u32], E => {
        set_elements::<E>(cpu, op.v1, single, 1, |control, index| {
            let integer: E = source.element(index);
            let is_negative = SIGNED && integer & E::sign_bit() != 0;
            let magnitude = if is_negative { integer.wrapping_neg() } else { integer };
            let number = Number::integer(is_negative, magnitude.into());
            rounded::<E>(number, control, options)
        })
    })
}

/// Rounds a number, and makes its bits.
///
/// - `S`: the size of the result.
/// - `number`: the number.
/// - `control`: the floating-point-control register.
/// - `options`: the rounding method.
fn rounded<S: BinaryFloat>(
    number: Number,
    control: &mut FloatControl,
    options: RoundingOptions,
) -> Result<S, Trap> {
    let result = number.round::<S>(control, options, 0)?;
    result.end()?;
    Ok(S::pack(result.number))
}

/// `VFLL`: changes the even elements to double size.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn lengthen(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let single = is_single(op.m4.number())?;
    let source = cpu.vector(op.v2);
    with_element!(cpu, op.m3.number(), [u32; 135: u64], E => {
        type Wide = <E as Narrow>::Wide;
        set_elements::<Wide>(cpu, op.v1, single, 2, |control, index| {
            E::number(source, index).pack_exact(control)
        })
    })
}

/// `VFLR`: changes the numbers to half the size, and rounds them. The results go into the even
/// elements. The odd elements do not change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn round(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let (single, options) = rounding_options(cpu, op)?;
    let [old, source] = [cpu.vector(op.v1), cpu.vector(op.v2)];
    // The mask has the size of the source. `E` is the type of the result.
    with_element!(cpu, op.m3.number().wrapping_sub(1), [u32; 135: u64], E => {
        type Wide = <E as Narrow>::Wide;
        set_elements::<Wide>(cpu, op.v1, single, 1, |control, index| {
            let number = Wide::number(source, index);
            let result = rounded::<E>(number, control, options)?;
            Ok(result.to_wide() << E::BITS | old.element::<Wide>(index).odd_half())
        })
    })
}

/// `VFI`: removes the digits after the point.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn integer_part(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let (single, options) = rounding_options(cpu, op)?;
    let source = cpu.vector(op.v2);
    with_element!(cpu, op.m3.number(), [u64; 135: u32 u128], E => {
        set_elements::<E>(cpu, op.v1, single, 1, |control, index| {
            let number = E::number(source, index);
            let (integer, loss) = number.integer_part(options.method);
            let result = integer.pack_exact(control)?;
            options.signal_loss(control, loss)?;
            Ok(result)
        })
    })
}
