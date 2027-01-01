// SPDX-License-Identifier: QPL-1.0

//! The `PFPO` instruction: it converts between hexadecimal, binary and decimal numbers.
//!
//! The conversions of Hyperion are not exact, and they do not obey most controls. Thus this
//! module is not a translation.

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::float::binary::{self, BinaryFloat, Kind};
use crate::float::decimal::{self, DecimalFloat, Exact, QuantumRule};
use crate::float::hexadecimal::{self, HexFloat, Shorten};
use crate::float::{FloatControl, FloatException, FloatSize, Loss, Rounding};
use crate::format::{E, Register};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};

/// The facility that adds the quantum exception.
const FLOAT_EXTENSION: u16 = 37;
/// The register of the function code.
const FUNCTION: Register = Register::new(0);
/// The register of the return code.
const RETURN_CODE: Register = Register::new(1);
/// The floating-point register of the result.
const RESULT: Register = Register::new(0);
/// The floating-point register of the number that the CPU converts.
const SOURCE: Register = Register::new(4);

/// The PFPO facility.
#[derive(Clone, Copy, Debug)]
pub struct FloatOperation;

impl Feature<ZArch> for FloatOperation {
    fn name(&self) -> &'static str {
        "float-operation"
    }

    fn facilities(&self) -> &'static [u16] {
        &[44]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["decimal-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0x010A), "PFPO", perform_operation);
    }
}

/// The base of a floating-point format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Radix {
    /// Base 16.
    Hexadecimal,
    /// Base 2.
    Binary,
    /// Base 10.
    Decimal,
}

impl Radix {
    /// Returns the base of a format, or nothing if the format does not exist.
    ///
    /// - `format`: the format code.
    const fn of(format: u8) -> Option<Self> {
        match format {
            0..=2 => Some(Self::Hexadecimal),
            5..=7 => Some(Self::Binary),
            8..=10 => Some(Self::Decimal),
            _ => None,
        }
    }
}

/// The function code in register 0.
#[derive(Clone, Copy, Debug)]
struct Function(u32);

impl Function {
    /// The program only wants to know if the CPU has the function.
    const TEST: u32 = 0x8000_0000;
    /// The code of the operation that converts numbers.
    const CONVERT: u32 = 1;
    /// Ignore an inexact result.
    const IGNORE_INEXACT: u32 = 0x80;
    /// Set the condition code after an overflow or an underflow, and do not cause a program
    /// interruption.
    const ALTERNATE_ACTION: u32 = 0x40;
    /// The two controls that are different for each base of the result.
    const RADIX_CONTROLS: u32 = 0x30;
    /// Hexadecimal result: a number that is too large is an overflow, and not an invalid
    /// operation.
    const REPORT_OVERFLOW: u32 = 0x20;
    /// Hexadecimal result: a number that is too small is an underflow.
    const REPORT_UNDERFLOW: u32 = 0x10;
    /// Decimal result: report the quantum exception.
    const REPORT_QUANTUM: u32 = 0x20;
    /// Decimal result: prefer the exponent zero, and not the largest exponent.
    const PREFER_ZERO: u32 = 0x10;

    /// Returns true if a control is on.
    ///
    /// - `control`: the bit of the control.
    const fn has(self, control: u32) -> bool {
        self.0 & control != 0
    }

    /// Returns the format code of the result.
    const fn target(self) -> u8 {
        (self.0 >> 16) as u8
    }

    /// Returns the format code of the number that the CPU converts.
    const fn source(self) -> u8 {
        (self.0 >> 8) as u8
    }

    /// Returns true if the CPU has the function.
    ///
    /// - `has_extension`: true if the CPU has the floating-point-extension facility.
    fn is_valid(self, has_extension: bool) -> bool {
        let (Some(target), Some(source)) = (Radix::of(self.target()), Radix::of(self.source()))
        else {
            return false;
        };
        let permitted = match target {
            Radix::Hexadecimal => Self::RADIX_CONTROLS,
            Radix::Binary => 0,
            Radix::Decimal if has_extension => Self::RADIX_CONTROLS,
            Radix::Decimal => Self::PREFER_ZERO,
        };
        self.0 >> 24 & 0x7F == Self::CONVERT
            && target != source
            && self.0 & Self::RADIX_CONTROLS & !permitted == 0
            && !matches!(self.0 & 15, 2..=7)
    }

    /// Returns the rounding method.
    ///
    /// - `control`: the floating-point-control register.
    fn rounding(self, control: FloatControl) -> Rounding {
        match self.0 & 15 {
            0 => control.decimal_rounding(),
            1 => control.binary_rounding(),
            method => Rounding::of_decimal_mode(method as u8 & 7),
        }
    }
}

/// The number that the CPU converts. A binary number can contain each hexadecimal number.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// A hexadecimal or binary number.
    Binary(binary::Number),
    /// A decimal number.
    Decimal(decimal::Number),
}

impl Source {
    /// Reads the number from its registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `format`: the format code of the number.
    fn read(cpu: &Cpu<ZArch>, format: u8) -> Self {
        /// Reads a hexadecimal number.
        fn hexadecimal<F: HexFloat>(cpu: &Cpu<ZArch>) -> Source {
            Source::Binary(HexFloat::unpack(F::read(cpu, SOURCE)).into())
        }
        /// Reads a binary number.
        fn binary<F: BinaryFloat>(cpu: &Cpu<ZArch>) -> Source {
            Source::Binary(BinaryFloat::unpack(F::read(cpu, SOURCE)))
        }
        /// Reads a decimal number.
        fn decimal<F: DecimalFloat>(cpu: &Cpu<ZArch>) -> Source {
            Source::Decimal(DecimalFloat::unpack(F::read(cpu, SOURCE)))
        }
        match format {
            0 => hexadecimal::<u32>(cpu),
            1 => hexadecimal::<u64>(cpu),
            2 => hexadecimal::<u128>(cpu),
            5 => binary::<u32>(cpu),
            6 => binary::<u64>(cpu),
            7 => binary::<u128>(cpu),
            8 => decimal::<u32>(cpu),
            9 => decimal::<u64>(cpu),
            _ => decimal::<u128>(cpu),
        }
    }
}

impl From<Source> for binary::Number {
    fn from(source: Source) -> Self {
        match source {
            Source::Binary(number) => number,
            Source::Decimal(number) => number.into(),
        }
    }
}

impl From<Source> for decimal::Number {
    fn from(source: Source) -> Self {
        match source {
            Source::Binary(number) => number.into(),
            Source::Decimal(number) => number,
        }
    }
}

/// The result of a conversion.
#[derive(Clone, Copy, Debug)]
struct Outcome<F> {
    /// The bits of the number.
    bits: F,
    /// The exponent that the CPU removed from the result, because the result is too large or
    /// too small, and causes an exception. Without this exception, there is no exponent.
    removed_exponent: Option<i32>,
    /// The program interruption that occurs after the CPU writes the result.
    trap: Option<Trap>,
}

/// A function that makes a result of the size `F`. If it returns a trap, the CPU writes no
/// result. Its parameters are the number, the function code, the rounding method and the
/// floating-point-control register.
type Convert<F> = fn(Source, Function, Rounding, &mut FloatControl) -> Result<Outcome<F>, Trap>;

/// `PFPO`: does an operation with floating-point numbers. There is only one operation: it
/// converts a number to a format with a different base.
///
/// The condition code is 0 if there is no exception, 1 if the instruction set a flag of the
/// floating-point-control register, and 2 if an overflow or an underflow does not cause a
/// program interruption because of the function code.
///
/// - `cpu`: the CPU that executes the instruction. Register 0 contains the function code.
/// - `_op`: no operands.
fn perform_operation(cpu: &mut Cpu<ZArch>, _op: E) -> Result<(), Trap> {
    if !cpu.has_all_float_registers() {
        return Err(Trap::FLOAT_REGISTER);
    }
    let function = Function(cpu.register(FUNCTION));
    let is_valid = function.is_valid(cpu.instructions().has_facility(FLOAT_EXTENSION));
    if function.has(Function::TEST) {
        cpu.set_register(RETURN_CODE, 0_u32);
        cpu.psw.condition = if is_valid { 0 } else { 3 };
        return Ok(());
    }
    if !is_valid {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    match function.target() {
        0 => convert::<u32>(cpu, function, to_hexadecimal),
        1 => convert::<u64>(cpu, function, to_hexadecimal),
        2 => convert::<u128>(cpu, function, to_hexadecimal),
        5 => convert::<u32>(cpu, function, to_binary),
        6 => convert::<u64>(cpu, function, to_binary),
        7 => convert::<u128>(cpu, function, to_binary),
        8 => convert::<u32>(cpu, function, to_decimal),
        9 => convert::<u64>(cpu, function, to_decimal),
        _ => convert::<u128>(cpu, function, to_decimal),
    }
}

/// Converts a number, and writes the result, the return code and the condition code.
///
/// - `F`: the size of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `function`: the function code.
/// - `convert`: the function that makes the result.
fn convert<F: FloatSize>(
    cpu: &mut Cpu<ZArch>,
    function: Function,
    convert: Convert<F>,
) -> Result<(), Trap> {
    let source = Source::read(cpu, function.source());
    let rounding = function.rounding(cpu.float_control);
    // Start without flags, to find the flags that the conversion sets.
    let mut control = cpu.float_control.without_flags();
    let outcome = convert(source, function, rounding, &mut control)?;
    let mut condition = u8::from(control.flags() != 0);

    outcome.bits.write(cpu, RESULT);
    cpu.set_register(RETURN_CODE, outcome.removed_exponent.unwrap_or(0) as u32);
    cpu.float_control.0 |= control.flags();
    if let Some(trap) = outcome.trap {
        if outcome.removed_exponent.is_none() || !function.has(Function::ALTERNATE_ACTION) {
            return Err(trap);
        }
        cpu.float_control.set_data_exception(trap.data);
        condition = 2;
    }
    cpu.psw.condition = condition;
    Ok(())
}

/// Makes a binary number. This is a [`Convert`] function.
fn to_binary<F: BinaryFloat>(
    source: Source,
    function: Function,
    rounding: Rounding,
    control: &mut FloatControl,
) -> Result<Outcome<F>, Trap> {
    let mut number = binary::Number::from(source);
    // One bit of the precision is not in the register, and one bit shows a quiet NaN.
    if number.is_nan() && number.significand << (F::PRECISION - 1) != 0 {
        number.remove_payload();
    }
    let options = binary::RoundingOptions {
        method: rounding,
        reports_inexact: !function.has(Function::IGNORE_INEXACT),
    };
    let exponent = number.keep(F::PRECISION as i32, rounding).0.exponent;
    let result = number.round::<F>(control, options, exponent.abs())?;
    Ok(Outcome {
        bits: F::pack(result.number),
        removed_exponent: result.is_scaled.then_some(exponent),
        trap: result.trap,
    })
}

/// Makes a decimal number. This is a [`Convert`] function.
fn to_decimal<F: DecimalFloat>(
    source: Source,
    function: Function,
    rounding: Rounding,
    control: &mut FloatControl,
) -> Result<Outcome<F>, Trap> {
    let mut number = decimal::Number::from(source);
    if number.is_nan() && number.digit_count() >= F::PRECISION as i32 {
        number.coefficient = 0;
    }
    let options = decimal::RoundingOptions {
        method: rounding,
        reports_inexact: !function.has(Function::IGNORE_INEXACT),
        reports_quantum: function.has(Function::REPORT_QUANTUM),
    };
    let preferred = if function.has(Function::PREFER_ZERO) { 0 } else { F::MAX_EXPONENT };
    let exact = Exact { rule: QuantumRule::LargerExponent, ..Exact::new(number, preferred) };
    let exponent = if number.is_finite() { number.rounded_exponent::<F>(rounding) } else { 0 };
    let result = exact.round::<F, F>(control, options, exponent.abs())?;
    Ok(Outcome {
        bits: F::pack(result.number),
        removed_exponent: result.is_scaled.then_some(exponent),
        trap: result.trap,
    })
}

/// Makes a hexadecimal number. This is a [`Convert`] function.
///
/// The format has no infinity and no NaN. Then there is an invalid operation, and the result
/// is the largest number.
fn to_hexadecimal<F: HexFloat>(
    source: Source,
    function: Function,
    rounding: Rounding,
    control: &mut FloatControl,
) -> Result<Outcome<F>, Trap>
where
    u128: Shorten<F>,
{
    use FloatException::{Invalid, Overflow, Underflow};

    /// The characteristic of a number that is 1 or more, and less than 16.
    const ONE_DIGIT: i32 = hexadecimal::EXCESS + 1;
    let number = binary::Number::from(source);
    let zero = hexadecimal::Number { negative: number.negative, ..Default::default() };
    let complete =
        |number, trap| Outcome { bits: F::pack_clean(number), removed_exponent: None, trap };
    let (mut result, mut loss) = match number.kind {
        Kind::Zero => return Ok(complete(zero, None)),
        Kind::Finite => hexadecimal::Number::from_binary(number, rounding),
        _ => {
            control.signal(Invalid)?;
            let negative = number.negative && !number.is_nan();
            return Ok(complete(hexadecimal::Number::largest(negative), None));
        }
    };

    let limit = match result.characteristic {
        128.. if function.has(Function::REPORT_OVERFLOW) => {
            Some((Overflow, hexadecimal::Number::largest(number.negative)))
        }
        128.. => {
            control.signal(Invalid)?;
            return Ok(complete(hexadecimal::Number::largest(number.negative), None));
        }
        0.. => None,
        _ if function.has(Function::REPORT_UNDERFLOW) => Some((Underflow, zero)),
        _ => {
            (result, loss) = (zero, Loss::Truncated);
            None
        }
    };
    if let Some((exception, limit)) = limit {
        if control.traps(exception) {
            let removed_exponent = Some(result.characteristic - ONE_DIGIT);
            result.characteristic = ONE_DIGIT;
            let trap = Some(Trap::data(loss.exception_code(exception as u8)));
            return Ok(Outcome { bits: F::pack(result), removed_exponent, trap });
        }
        control.set_flag(exception);
        (result, loss) = (limit, Loss::Truncated);
    }
    let options = binary::RoundingOptions {
        method: rounding,
        reports_inexact: !function.has(Function::IGNORE_INEXACT),
    };
    Ok(complete(result, options.signal_loss(control, loss).err()))
}
