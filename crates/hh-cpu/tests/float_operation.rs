// SPDX-License-Identifier: QPL-1.0

//! Tests of the `PFPO` instruction. The file `data/float_operation.txt` contains more
//! operands.

mod support;

use hh_cpu::float::FloatControl;
use hh_cpu::float::binary::{self, BinaryFloat};
use hh_cpu::float::decimal::{self, DecimalFloat};
use hh_cpu::format::Register;
use hh_cpu::{Arch, Cr0, ProgramCode, ZArch};
use hh_processor::Processor;
use support::{Machine, START, run_float, running_psw};

/// The place of the data-exception code.
const DATA_EXCEPTION_CODE: u64 = 0x93;
/// The bit that permits all floating-point registers.
const ALL: u64 = Cr0::ALL_FLOAT_REGISTERS;
/// The mask of the overflow exception.
const OVERFLOW_MASK: u32 = 0x2000_0000;

/// Makes a machine that permits all floating-point registers.
///
/// - `features`: the features that are off.
fn machine(features: &[&str]) -> Machine<ZArch> {
    // AHI 7,0
    run_float("A77A 0000", features, ALL, 0, &[]).0
}

/// Runs `PFPO`. Floating-point registers 0 and 2 are zero before the instruction.
///
/// - `machine`: the machine.
/// - `function`: the function code.
/// - `control`: the floating-point-control register.
/// - `source`: the number that the instruction converts. A short or long number is at the
///   left.
/// - returns: the program interruption codes.
fn execute(machine: &mut Machine<ZArch>, function: u32, control: u32, source: u128) -> Vec<u16> {
    machine.cpu.float_control = FloatControl(control);
    for (register, value) in [(0, 0), (2, 0), (4, (source >> 64) as u64), (6, source as u64)] {
        machine.cpu.set_float_register(Register::new(register), value);
    }
    // The left half of register 0 has no effect, and the left half of register 1 must not
    // change.
    machine.cpu.set_register(Register::new(0), 0xFFFF_FFFF_0000_0000 | u64::from(function));
    machine.cpu.set_register(Register::new(1), u64::MAX);
    machine.write_hex(START, "010A");
    machine.write(ZArch::RESTART.new, &running_psw::<ZArch>(START));
    machine.cpu.restart();
    machine.cpu.run(1);
    machine.take_codes()
}

/// Runs `PFPO` on a new machine. Returns the machine and the program interruption codes. See
/// [`execute`] for the other parameters.
///
/// - `features`: the features that are off.
fn run(features: &[&str], function: u32, control: u32, source: u128) -> (Machine<ZArch>, Vec<u16>) {
    let mut machine = machine(features);
    let codes = execute(&mut machine, function, control, source);
    (machine, codes)
}

/// Converts a number, and returns the contents of registers 0 and 2. There must be no program
/// interruption.
///
/// - `machine`: the machine.
/// - `function`: the function code.
/// - `source`: the number.
fn convert(machine: &mut Machine<ZArch>, function: u32, source: u128) -> u128 {
    assert_eq!(execute(machine, function, 0, source), []);
    let [high, low] = [0, 2].map(|register| machine.cpu.float_register(Register::new(register)));
    u128::from(high) << 64 | u128::from(low)
}

/// Returns the contents of two registers that contain a long decimal number.
///
/// - `coefficient`: the coefficient.
/// - `exponent`: the exponent of ten.
fn long(coefficient: u64, exponent: i32) -> u128 {
    let number = decimal::Number::finite(false, coefficient.into(), exponent);
    u128::from(<u64 as DecimalFloat>::pack(number)) << 64
}

/// Makes the bits of an extended decimal number with a minus sign and the coefficient one.
///
/// - `exponent`: the exponent of ten.
fn minus_power(exponent: i32) -> u128 {
    DecimalFloat::pack(decimal::Number::finite(true, 1, exponent))
}

/// Decodes a decimal number of any size.
///
/// - `bits`: the bits of the number.
fn decode<F: DecimalFloat>(bits: F) -> decimal::Number {
    bits.unpack()
}

/// Makes random numbers.
fn random() -> impl Iterator<Item = u64> {
    std::iter::successors(Some(1_u64), |number| {
        Some(number.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F))
    })
    .map(|number| number ^ number >> 31)
}

#[test]
fn binary_results_agree_with_the_host() {
    let mut machine = machine(&[]);
    for (coefficient, exponent) in random().zip(random().skip(1)).take(3000) {
        let coefficient = coefficient % 10_u64.pow(1 + (exponent >> 32) as u32 % 16);
        let exponent = (exponent % 680) as i32 - 360;
        // Convert DFP long to BFP long, and round to the nearest number.
        let actual = (convert(&mut machine, 0x0106_0908, long(coefficient, exponent)) >> 64) as u64;
        let wanted: f64 = format!("{coefficient}E{exponent}").parse().unwrap();
        assert_eq!(actual, wanted.to_bits(), "{coefficient}E{exponent}");
    }
}

#[test]
fn decimal_results_agree_with_the_host() {
    let mut machine = machine(&[]);
    for bits in random().take(3000) {
        let source = f64::from_bits(bits);
        if !source.is_finite() {
            continue;
        }
        // Convert BFP long to DFP long, and round to the nearest number.
        let result = (convert(&mut machine, 0x0109_0608, u128::from(bits) << 64) >> 64) as u64;
        let decimal::Number { negative, coefficient, exponent, .. } = decode(result);
        let sign = if negative { "-" } else { "" };
        let wanted: f64 = format!("{source:.15e}").parse().unwrap();
        assert_eq!(format!("{sign}{coefficient}E{exponent}").parse(), Ok(wanted), "{source:e}");
    }
}

#[test]
fn a_short_number_returns_from_a_longer_format() {
    let mut machine = machine(&[]);
    for bits in random().take(3000) {
        let number = (bits >> 32) as u32;
        // BFP short to DFP long, and back. A NaN with a large payload also fits.
        let source = u128::from(number) << 96;
        let longer = convert(&mut machine, 0x0109_0508, source);
        let wanted = match BinaryFloat::unpack(number) {
            nan if nan.is_signaling() => number | 1 << 22,
            _ => number,
        };
        assert_eq!(
            (convert(&mut machine, 0x0105_0908, longer) >> 96) as u32,
            wanted,
            "{number:08X}"
        );
    }
}

#[test]
fn a_control_selects_the_exponent_of_an_exact_decimal_result() {
    let mut machine = machine(&[]);
    // The value, and the coefficient and exponent of a DFP short result without the control
    // and with it.
    for (value, largest, nearest) in [
        ("0", (0, 90), (0, 0)),
        ("0.125", (125, -3), (125, -3)),
        ("1", (1, 0), (1, 0)),
        ("10", (1, 1), (10, 0)),
        ("1000", (1, 3), (1000, 0)),
        ("9999", (9999, 0), (9999, 0)),
        ("1E6", (1, 6), (1_000_000, 0)),
        ("1E10", (1, 10), (1_000_000, 4)),
        ("1E15", (1, 15), (1_000_000, 9)),
    ] {
        let source = u128::from(value.parse::<f64>().unwrap().to_bits()) << 64;
        for (function, (coefficient, exponent)) in [(0x0108_0608, largest), (0x0108_0618, nearest)]
        {
            let result = decode((convert(&mut machine, function, source) >> 96) as u32);
            assert_eq!(result, decimal::Number::finite(false, coefficient, exponent), "{value}");
        }
    }
    // The quantum exception occurs only if the exponent is larger than zero.
    for (value, function, flags) in [
        (1E10, 0x0108_0638, 0x0004_0000),
        (1E10, 0x0108_0628, 0),
        (1E6, 0x0108_0638, 0),
        (0.125, 0x0108_0638, 0),
        (0.1, 0x0108_0628, 0x000C_0000),
        (0.1, 0x0108_06A8, 0x0004_0000),
    ] {
        let source = u128::from(f64::to_bits(value)) << 64;
        let (machine, _) = run(&[], function, 0, source);
        assert_eq!(machine.cpu.float_control.0, flags, "{value} {function:08X}");
        assert_eq!(machine.cpu.psw.condition, u8::from(flags != 0));
    }
}

#[test]
fn very_large_and_very_small_numbers_are_correct() {
    let mut machine = machine(&[]);
    // The largest BFP extended number is 1.18973149535723176508575932662800702E4932.
    let largest =
        decimal::Number::finite(false, 1_189_731_495_357_231_765_085_759_326_628_007, 4899);
    let source = BinaryFloat::pack(binary::Number::finite(false, 16383, u128::MAX << 15));
    assert_eq!(decode(convert(&mut machine, 0x010A_0709, source)), largest);
    // The smallest BFP extended number is 6.47517511943802511092443895822764655E-4966.
    let smallest =
        decimal::Number::finite(false, 6_475_175_119_438_025_110_924_438_958_227_647, -4999);
    assert_eq!(decode(convert(&mut machine, 0x010A_0708, 1)), smallest);
    // The largest power of ten that is a BFP extended number has the exponent 48.
    for exponent in 0..=48 {
        let (machine, _) = run(&[], 0x0107_0A08, 0, minus_power(exponent));
        assert_eq!(machine.cpu.float_control.0, 0, "1E{exponent}");
    }
    let (machine, _) = run(&[], 0x0107_0A08, 0, minus_power(49));
    assert_eq!(machine.cpu.float_control.0, 0x0008_0000);
}

#[test]
fn the_test_bit_only_examines_the_function() {
    /// Examines one function with the test bit and without it.
    fn check(machine: &mut Machine<ZArch>, function: u32, is_valid: bool) {
        let codes = execute(machine, 0x8000_0000 | function, 0, 0x3FF0 << 112);
        assert_eq!(codes, [], "{function:08X}");
        assert_eq!(machine.cpu.psw.condition, if is_valid { 0 } else { 3 }, "{function:08X}");
        // The left half of the register does not change.
        assert_eq!(machine.cpu.general_register(1), 0xFFFF_FFFF_0000_0000);
        assert_eq!(machine.cpu.float_register(Register::new(0)), 0);

        let codes = execute(machine, function, 0, 0x3FF0 << 112);
        let wanted = if is_valid { vec![] } else { vec![ProgramCode::SPECIFICATION.0] };
        assert_eq!(codes, wanted, "{function:08X}");
    }

    let mut all = machine(&[]);
    let formats = [0, 1, 2, 5, 6, 7, 8, 9, 10];
    for target in 0..12 {
        for source in 0..12 {
            let base = |format: u32| {
                if format < 5 {
                    16
                } else if format < 8 {
                    2
                } else {
                    10
                }
            };
            let is_valid = formats.contains(&target)
                && formats.contains(&source)
                && base(target) != base(source);
            check(&mut all, 1 << 24 | target << 16 | source << 8 | 8, is_valid);
        }
    }
    // The operation, the rounding method, and the controls for a binary and a decimal result.
    check(&mut all, 0x0006_0908, false);
    check(&mut all, 0x0206_0908, false);
    for method in 0..16 {
        check(&mut all, 0x0106_0900 | method, !(2..8).contains(&method));
    }
    check(&mut all, 0x0106_09C8, true);
    check(&mut all, 0x0106_0918, false);
    check(&mut all, 0x0106_0928, false);
    check(&mut all, 0x0109_0638, true);
    let without_extension = ["float-extension", "binary-float-integers", "decimal-float-integers"];
    let mut machine = machine(&without_extension);
    check(&mut machine, 0x0109_0618, true);
    check(&mut machine, 0x0109_0628, false);
    check(&mut machine, 0x0101_0638, true);
}

#[test]
fn an_overflow_has_an_alternate_action() {
    // 1E300 to BFP short. The exponent of two is 996.
    let source = long(1, 300);
    let scaled = 1E300 / 2_f64.powi(996);
    for (function, codes, condition) in [(0x0105_0908, vec![7], 0), (0x0105_0948, vec![], 2)] {
        let (machine, actual) = run(&[], function, OVERFLOW_MASK, source);
        assert_eq!(actual, codes);
        if codes.is_empty() {
            assert_eq!(machine.cpu.psw.condition, condition);
        } else {
            assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [0x28]);
        }
        let result = (machine.cpu.float_register(Register::new(0)) >> 32) as u32;
        assert_eq!(f32::from_bits(result), scaled as f32);
        assert_eq!(machine.gr(1), 996);
        assert_eq!(machine.cpu.float_control.0, OVERFLOW_MASK | 0x2800);
    }
}

#[test]
fn a_hexadecimal_result_has_no_infinity() {
    const INFINITY: u128 = 0x7FF0 << 112;
    const NAN: u128 = 0xFFF8 << 112;
    /// Minus 2 to the power 252. This is the first number that is too large.
    const LARGE: u128 = 0xCFB0 << 112;
    /// A number that is too small.
    const SMALL: u128 = 0x1000 << 112;
    let largest = 0x7FFF_FFFF_u32;
    for (source, function, result, flags) in [
        (INFINITY, 0x0100_0608, largest, 0x0080_0000),
        (INFINITY | 1 << 127, 0x0100_0608, largest | 1 << 31, 0x0080_0000),
        (NAN, 0x0100_0608, largest, 0x0080_0000),
        (LARGE, 0x0100_0608, largest | 1 << 31, 0x0080_0000),
        (LARGE, 0x0100_0628, largest | 1 << 31, 0x0028_0000),
        (SMALL, 0x0100_0608, 0, 0x0008_0000),
        (SMALL, 0x0100_0618, 0, 0x0018_0000),
        (SMALL | 1 << 127, 0x0100_0698, 1 << 31, 0x0010_0000),
    ] {
        let (machine, codes) = run(&[], function, 0, source);
        assert_eq!(codes, []);
        let actual = (machine.cpu.float_register(Register::new(0)) >> 32) as u32;
        assert_eq!(actual, result, "{source:032X} {function:08X}");
        assert_eq!(machine.cpu.float_control.0, flags, "{source:032X} {function:08X}");
        assert_eq!(machine.cpu.psw.condition, 1);
    }
}

#[test]
fn the_control_program_must_permit_the_instruction() {
    let (machine, code) = run_float::<ZArch>("010A", &[], 0, 0, &[]);
    assert_eq!(code, ProgramCode::DATA.0);
    assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [1]);
    let (_, code) = run_float::<ZArch>("010A", &["float-operation"], ALL, 0, &[]);
    assert_eq!(code, ProgramCode::OPERATION.0);
}
