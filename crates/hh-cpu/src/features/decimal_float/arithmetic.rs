// SPDX-License-Identifier: QPL-1.0
// DFP.C        (C) Copyright Roger Bowler, 2007-2012
//              (C) and others 2024
// Translated to Rust from dfp.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that calculate with two decimal numbers.

use super::rounding_options;
use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::float::decimal::{Calculation, DecimalFloat, Kind, Number};
use crate::float::{FloatException, read_checked};
use crate::format::{Register, RrfA};
use crate::program::Trap;

/// Reads two operands, and examines the registers.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn operands<S: DecimalFloat>(cpu: &Cpu<ZArch>, op: RrfA) -> Result<[Number; 2], Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    Ok([read_checked::<_, S>(cpu, op.r2)?.unpack(), read_checked::<_, S>(cpu, op.r3)?.unpack()])
}

/// Calculates, rounds the result, and writes it. Returns the result, and the program
/// interruption that occurs at the end of the instruction.
///
/// - `S`: the size of the numbers.
/// - `C`: the operation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m4` is the rounding method.
#[inline(always)]
fn calculate<S: DecimalFloat, C: Calculation>(
    cpu: &mut Cpu<ZArch>,
    op: RrfA,
) -> Result<(Number, Result<(), Trap>), Trap> {
    let numbers = operands::<S>(cpu, op)?;
    let options = rounding_options(cpu, op.m4, Register::new(0));
    let exact = C::exact::<S>(numbers, options.method);
    let result = exact.round::<S, S>(&mut cpu.float_control, options, S::SCALE)?;
    S::pack(result.number).write(cpu, op.r1);
    Ok((result.number, result.end()))
}

/// `ADTR`, `AXTR`, `SDTR`, `SXTR`: adds or subtracts, and sets the condition code.
///
/// - `S`: the size of the numbers.
/// - `C`: the operation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn add<S: DecimalFloat, C: Calculation>(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    let (number, result) = calculate::<S, C>(cpu, op)?;
    cpu.psw.condition = number.condition();
    result
}

/// `MDTR`, `MXTR`, `DDTR`, `DXTR`: multiplies or divides.
///
/// - `S`: the size of the numbers.
/// - `C`: the operation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_or_divide<S: DecimalFloat, C: Calculation>(
    cpu: &mut Cpu<ZArch>,
    op: RrfA,
) -> Result<(), Trap> {
    calculate::<S, C>(cpu, op)?.1
}

/// `QADTR`, `QAXTR`: gives the third operand the exponent of the second operand.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m4` is the rounding method.
pub fn quantize<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    let [pattern, number] = operands::<S>(cpu, op)?;
    let result = if let Some(nan) = Number::select_nan([pattern, number]) {
        Err(nan)
    } else {
        match (pattern.is_finite(), number.is_finite()) {
            (true, true) => Ok(pattern.exponent),
            (false, false) => Err(number),
            _ => Err(Number::INVALID),
        }
    };
    change_exponent::<S>(cpu, op, number, result, |number, exponent, method| {
        number.quantize::<S>(exponent, method)
    })
}

/// `RRDTR`, `RRXTR`: rounds the third operand to a number of digits.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the general register with the number of digits. `m4` is the
///   rounding method.
pub fn reround<S: DecimalFloat>(cpu: &mut Cpu<ZArch>, op: RrfA) -> Result<(), Trap> {
    cpu.require_decimal_float()?;
    S::require(cpu, op.r1)?;
    let number = read_checked::<_, S>(cpu, op.r3)?.unpack();
    let digits = cpu.register::<u32>(op.r2) as i32 & 0x3F;
    let result = if number.is_finite() { Ok(digits) } else { Err(number) };
    change_exponent::<S>(cpu, op, number, result, |number, digits, method| {
        number.with_digits::<S>(digits, method)
    })
}

/// Changes the exponent of a number, and writes the result.
///
/// - `S`: the size of the numbers.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
/// - `number`: the number.
/// - `parameter`: the parameter of `change`. If the operands are not finite, this is the
///   result of the instruction.
/// - `change`: changes the number. It returns no number if the operation is not valid.
fn change_exponent<S: DecimalFloat>(
    cpu: &mut Cpu<ZArch>,
    op: RrfA,
    number: Number,
    parameter: Result<i32, Number>,
    change: impl FnOnce(Number, i32, crate::float::Rounding) -> Option<(Number, crate::float::Loss)>,
) -> Result<(), Trap> {
    let options = rounding_options(cpu, op.m4, Register::new(0));
    let parameter = match parameter {
        Ok(parameter) => parameter,
        Err(special) => {
            let result = special.quiet(&mut cpu.float_control)?;
            S::pack(result).write(cpu, op.r1);
            return Ok(());
        }
    };
    let Some((result, loss)) = change(number, parameter, options.method) else {
        cpu.float_control.signal(FloatException::Invalid)?;
        S::pack(Number::of_kind(Kind::QuietNan, false)).write(cpu, op.r1);
        return Ok(());
    };
    S::pack(result).write(cpu, op.r1);
    options.signal(&mut cpu.float_control, loss, result.exponent != number.exponent)
}
