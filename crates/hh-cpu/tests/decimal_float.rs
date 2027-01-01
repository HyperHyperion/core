// SPDX-License-Identifier: QPL-1.0

//! Tests of the decimal floating-point instructions. `hyperion.rs` contains more operands.
//! Most tests here are for results that are not the same as the results of Hyperion.

mod support;

use hh_cpu::float::decimal::{DecimalFloat, Kind, Number};
use hh_cpu::format::Register;
use hh_cpu::{Cr0, ProgramCode, ZArch};
use support::{Machine, run_float};

/// The place of the data-exception code.
const DATA_EXCEPTION_CODE: u64 = 0x93;
/// The bit that permits all floating-point registers.
const ALL: u64 = Cr0::ALL_FLOAT_REGISTERS;
/// The flags of the floating-point-control register.
const INEXACT: u32 = 0x0008_0000;
const QUANTUM: u32 = 0x0004_0000;
const INVALID: u32 = 0x0080_0000;

/// Makes the bits of a long number.
///
/// - `coefficient`: the coefficient and the sign.
/// - `exponent`: the exponent of ten.
fn long(coefficient: i64, exponent: i32) -> u64 {
    u64::pack(Number::finite(coefficient < 0, coefficient.unsigned_abs().into(), exponent))
}

/// Makes the bits of a long infinity or NaN.
///
/// - `kind`: the kind of the number.
/// - `payload`: the payload.
fn special(kind: Kind, payload: u128) -> u64 {
    u64::pack(Number { coefficient: payload, ..Number::of_kind(kind, false) })
}

/// Runs one instruction, and examines the result in register 0.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `float_control`: the floating-point-control register.
/// - `operands`: the contents of registers 2 and 4.
/// - `wanted`: the contents of register 0 after the instruction.
/// - `wanted_control`: the floating-point-control register after the instruction.
#[track_caller]
fn check(
    instruction: &str,
    float_control: u32,
    operands: [u64; 2],
    wanted: u64,
    wanted_control: u32,
) {
    let registers = [(2, operands[0]), (4, operands[1])];
    let (machine, _) = run_float::<ZArch>(instruction, &[], ALL, float_control, &registers);
    let actual = machine.cpu.float_register(Register::new(0));
    assert_eq!(u64::unpack(actual), u64::unpack(wanted), "{instruction}");
    let actual = machine.cpu.float_control.0;
    assert_eq!(actual, wanted_control, "{instruction}: the control register is {actual:08X}");
}

#[test]
fn each_group_of_digits_has_one_code() {
    for coefficient in 0..1000 {
        let bits = u32::pack(Number::finite(false, coefficient, 0));
        assert_eq!(u32::unpack(bits).coefficient, coefficient);
    }
    // 888 and 999 have four codes each.
    assert_eq!(u32::unpack(0x2250_006E).coefficient, 888);
    assert_eq!(u32::unpack(0x2250_036E).coefficient, 888);
    assert_eq!(u32::unpack(0x2250_03FF).coefficient, 999);
}

#[test]
fn a_mask_selects_the_rounding_method() {
    // 2.5 and -2.5 to an integer with FIDTR 0,M3,2. Method 0 is to the nearest even number.
    for (method, positive, negative) in [
        (8, 2, -2),
        (9, 2, -2),
        (10, 3, -2),
        (11, 2, -3),
        (12, 3, -3),
        (13, 2, -2),
        (14, 3, -3),
        (15, 2, -2),
        (1, 3, -3),
        (5, 2, -2),
        (6, 3, -2),
        (7, 2, -3),
    ] {
        let instruction = format!("B3D7 {method:X}002");
        let flags = if method < 8 { INEXACT | QUANTUM } else { INEXACT };
        check(&instruction, 0, [long(25, -1), 0], long(positive, 0), flags);
        check(&instruction, 0, [long(-25, -1), 0], long(negative, 0), flags);
    }
    // The method that prepares for a shorter number changes a last digit of 0 or 5.
    check("B3D7 F002", 0, [long(101, -1), 0], long(11, 0), INEXACT);
    check("B3D7 F002", 0, [long(151, -1), 0], long(16, 0), INEXACT);
    check("B3D7 F002", 0, [long(169, -1), 0], long(16, 0), INEXACT);
}

#[test]
fn arithmetic_obeys_the_mask_and_the_rounding_mode() {
    let operands = [long(1, 0), long(3, 0)];
    let (truncated, incremented) = (3_333_333_333_333_333, 3_333_333_333_333_334);
    // DDTR 0,2,4 with the current rounding mode, and then with M4=10
    check("B3D1 4002", 0, operands, long(truncated, -16), INEXACT);
    check("B3D1 4002", 0x20, operands, long(incremented, -16), INEXACT | 0x20);
    check("B3D1 4A02", 0, operands, long(incremented, -16), INEXACT);
    // M4=5 rounds toward zero, and reports the quantum exception.
    check("B3D1 4502", 0x20, operands, long(truncated, -16), INEXACT | QUANTUM | 0x20);
}

#[test]
fn quantize_changes_the_third_operand() {
    // QADTR 0,4,2,0: register 2 gives the exponent, and register 4 gives the number.
    let pattern = long(1, -2);
    check("B3F5 4002", 0, [pattern, long(12345, -4)], long(123, -2), INEXACT);
    check("B3F5 4002", 0, [pattern, long(7, 0)], long(700, -2), 0);
    let nan = special(Kind::QuietNan, 0);
    check("B3F5 4002", 0, [pattern, long(1, 15)], nan, INVALID);
    check("B3F5 4002", 0, [pattern, special(Kind::Infinity, 0)], nan, INVALID);
}

#[test]
fn a_zero_divisor_and_an_infinite_divisor_are_different() {
    // DDTR 0,2,4,1. The quotient of a number and infinity has the smallest exponent.
    let infinity = special(Kind::Infinity, 0);
    check("B3D1 4002", 0, [long(5, 0), long(0, 0)], infinity, 0x0040_0000);
    check("B3D1 4102", 0, [long(5, 0), infinity], long(0, -398), QUANTUM);
    check("B3D1 4002", 0, [long(0, 0), long(0, 0)], special(Kind::QuietNan, 0), INVALID);
}

#[test]
fn a_trap_gives_a_result_with_a_changed_exponent() {
    // MDTR 0,2,4 with 1E300 and 1E300, and the overflow mask. Code 20 is an exact overflow.
    let large = [long(1, 300), long(1, 300)];
    check("B3D0 4002", 0x2000_0000, large, long(1, 24), 0x2000_2000);
    // The underflow mask, with 1E-300 and 1E-300
    let small = [long(1, -300), long(1, -300)];
    check("B3D0 4002", 0x1000_0000, small, long(1, -24), 0x1000_1000);
}

#[test]
fn a_long_shift_gives_zero() {
    // SLDT 0,2,20 and SRDT 0,2,20
    let number = long(-123, 5);
    let zero = u64::pack(Number::finite(true, 0, 5));
    for instruction in ["ED20 0014 0040", "ED20 0014 0041"] {
        check(instruction, 0, [number, 0], zero, 0);
    }
}

#[test]
fn a_shorter_nan_loses_digits_on_the_left() {
    // LDXTR 0,0,1,8 keeps a signaling NaN. The payload has 20 digits.
    let payload = 12_345_678_901_234_567_890;
    let bits =
        u128::pack(Number { coefficient: payload, ..Number::of_kind(Kind::SignalingNan, true) });
    let registers = [(1, (bits >> 64) as u64), (3, bits as u64)];
    let (machine, code) = run_float::<ZArch>("B3DD 0801", &[], ALL, 0, &registers);
    let result = u64::unpack(machine.cpu.float_register(Register::new(0)));
    assert_eq!((code, result.kind), (0, Kind::SignalingNan));
    assert_eq!((result.negative, result.coefficient), (true, payload % 10_u128.pow(15)));
}

#[test]
fn integers_without_a_sign_cannot_be_negative() {
    // CLGDTR 1,0,2,0 with -0.4 and with -7
    for (number, condition, flags) in [(long(-4, -1), 1, INEXACT), (long(-7, 0), 3, INVALID)] {
        let (machine, _) = run_float::<ZArch>("B942 0012", &[], ALL, 0, &[(2, number)]);
        assert_eq!(machine.cpu.register::<u64>(Register::new(1)), 0);
        assert_eq!(machine.cpu.psw.condition, condition);
        assert_eq!(machine.cpu.float_control.0, flags);
    }
}

#[test]
fn lost_digits_can_cause_a_decimal_overflow() {
    // LLILH 0,mask; SPM 0; LD 0,300; CPDT 0,800(2),9; the program mask permits the interruption.
    // Without it, the operation exception after the program is the first interruption.
    let (end, overflow) = (ProgramCode::OPERATION.0, ProgramCode::DECIMAL_OVERFLOW.0);
    for (mask, code) in [("00", end), ("04", overflow)] {
        let mut machine = Machine::<ZArch>::new();
        machine.write(0x300, &long(-98_765, 0).to_be_bytes());
        machine.cpu.set_control_register(Register::new(0), ALL);
        machine.run(&format!("A50E {mask}00 0400 6800 0300 ED01 0800 09AC"));
        assert_eq!(machine.take_codes(), [code]);
        assert_eq!(machine.read(0x800, 2), [0x76, 0x5D]);
    }
}

#[test]
fn a_zero_result_can_have_a_plus_sign() {
    // LD 0,300; CZDT 0,800(2),D and CPDT 0,810(2),F. The last digits of the number are zero.
    let mut machine = Machine::<ZArch>::new();
    machine.write(0x300, &long(-7000, 0).to_be_bytes());
    machine.cpu.set_control_register(Register::new(0), ALL);
    machine.run("6800 0300 ED01 0800 0DA8 ED01 0810 0BAC");
    assert_eq!(machine.read(0x800, 2), [0x30, 0xC0]);
    assert_eq!(machine.read(0x810, 2), [0x00, 0x0F]);
}

#[test]
fn a_new_control_register_signals_the_old_flags() {
    // SFASR 1: the old flags are inexact and overflow, and the new masks permit overflow.
    let (mut machine, _) = run_float::<ZArch>("A71A 0000", &[], ALL, 0x0028_0000, &[]);
    machine.cpu.set_register(Register::new(1), 0x2000_0000_u32);
    machine.run("B385 0010");
    assert_eq!(machine.take_codes(), [ProgramCode::DATA.0]);
    assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [0x2B]);
}

#[test]
fn the_control_program_must_permit_the_instructions() {
    let registers = [(2, long(1, 0)), (4, long(1, 0))];
    let (machine, code) = run_float::<ZArch>("B3D2 4002", &[], 0, 0, &registers);
    assert_eq!(code, ProgramCode::DATA.0);
    assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [3]);
    // AXTR 0,2,4: register 2 is not the first register of a pair.
    let (_, code) = run_float::<ZArch>("B3DA 4002", &[], ALL, 0, &registers);
    assert_eq!(code, ProgramCode::SPECIFICATION.0);
}
