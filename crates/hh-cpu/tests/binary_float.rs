// SPDX-License-Identifier: QPL-1.0

//! Tests of the binary floating-point instructions. `hyperion.rs` contains more operands.
//! Most tests here are for results that are not the same as the results of Hyperion.

mod support;

use hh_cpu::float::FloatControl;
use hh_cpu::format::Register;
use hh_cpu::{Arch, Cr0, Esa390, FeatureSet, ProgramCode, ZArch};
use hh_processor::Processor;
use support::{Machine, START, running_psw};

/// The place of the data-exception code.
const DATA_EXCEPTION_CODE: u64 = 0x93;
/// The bit that permits all floating-point registers.
const ALL: u64 = Cr0::ALL_FLOAT_REGISTERS;
/// The flag for an inexact result.
const INEXACT: u32 = 0x0008_0000;
/// The long numbers 1 and 3.
const ONE: u64 = 0x3FF0_0000_0000_0000;
const THREE: u64 = 0x4008_0000_0000_0000;

/// Runs one instruction.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `features`: the features that are off.
/// - `control`: control register 0.
/// - `float_control`: the floating-point-control register.
/// - `registers`: the numbers and the contents of the floating-point registers.
/// - returns: the machine, and the program interruption code or zero.
fn run<A: Arch>(
    instruction: &str,
    features: &[&str],
    control: u64,
    float_control: u32,
    registers: &[(u8, u64)],
) -> (Machine<A>, u16) {
    let mut set = FeatureSet::<A>::default();
    for name in features {
        set.set(name, false).unwrap();
    }
    let mut machine = Machine::<A>::with_storage(&set, 0x1_0000);
    machine.write_hex(START, instruction);
    machine.write(A::RESTART.new, &running_psw::<A>(START));
    machine.cpu.set_control_register(Register::new(0), control);
    machine.cpu.float_control = FloatControl(float_control);
    for &(number, value) in registers {
        machine.cpu.set_float_register(Register::new(number), value);
    }
    machine.cpu.restart();
    machine.cpu.run(1);
    let code = machine.take_codes().first().copied().unwrap_or(0);
    (machine, code)
}

/// Runs one instruction of z/Architecture, and examines the result.
///
/// - `instruction`, `float_control`, `registers`: see [`run`].
/// - `wanted`: the contents of floating-point registers after the instruction.
/// - `wanted_control`: the contents of the floating-point-control register.
fn check(
    instruction: &str,
    float_control: u32,
    registers: &[(u8, u64)],
    wanted: &[(u8, u64)],
    wanted_control: u32,
) {
    let (machine, _) = run::<ZArch>(instruction, &[], ALL, float_control, registers);
    for &(number, value) in wanted {
        let actual = machine.cpu.float_register(Register::new(number));
        assert_eq!(actual, value, "{instruction}: register {number} is {actual:016X}");
    }
    let actual = machine.cpu.float_control.0;
    assert_eq!(actual, wanted_control, "{instruction}: the control register is {actual:08X}");
}

#[test]
fn the_host_and_the_exact_arithmetic_give_the_same_results() {
    // With the inexact flag, the CPU uses the host arithmetic. Without the flag, it does not.
    let third = 0x3FD5_5555_5555_5555;
    for (instruction, wanted) in [
        ("B31D 0002", third),                 // DDBR 0,2
        ("B315 0002", 0x3FFB_B67A_E858_4CAA), // SQDBR 0,2
        ("B31A 0004", 0x3FF1_9999_9999_999A), // ADBR 0,4
        ("B31B 0004", 0x3FEC_CCCC_CCCC_CCCD), // SDBR 0,4
        ("B31C 0004", 0x3FB9_9999_9999_999A), // MDBR 0,4
        ("B31E 0044", 0x3FF0_28F5_C28F_5C29), // MADBR 0,4,4
        ("B31F 0044", 0xBFEF_AE14_7AE1_47AE), // MSDBR 0,4,4
    ] {
        let registers = [(0, ONE), (2, THREE), (4, 0x3FB9_9999_9999_999A)];
        for float_control in [0, INEXACT] {
            let wanted_control = if instruction == "B31C 0004" { float_control } else { INEXACT };
            check(instruction, float_control, &registers, &[(0, wanted)], wanted_control);
        }
    }
}

#[test]
fn a_result_near_the_limits_does_not_use_the_host() {
    // The product is smaller than the smallest normal number before the CPU rounds it.
    let (small, factor) = (0x0010_0000_0000_0000, 0x3FEF_FFFF_FFFF_FFFF);
    let underflow = 0x0018_0000;
    check("B31C 0002", INEXACT, &[(0, small), (2, factor)], &[(0, small)], underflow);
    // The sum is too large.
    let largest = 0x7FEF_FFFF_FFFF_FFFF;
    let overflow = 0x0028_0000;
    check("B31A 0000", INEXACT, &[(0, largest)], &[(0, 0x7FF0_0000_0000_0000)], overflow);
}

#[test]
fn rounding_to_zero_keeps_an_overflow_finite() {
    // MEEBR 0,2 with 2**100 and 2**100
    let number = 0x7180_0000_0000_0000;
    for (mode, wanted) in [(0, 0x7F80_0000), (1, 0x7F7F_FFFF), (2, 0x7F80_0000), (3, 0x7F7F_FFFF)] {
        let registers = [(0, number), (2, number)];
        check("B317 0002", mode, &registers, &[(0, wanted << 32)], 0x0028_0000 | mode);
    }
}

#[test]
fn a_trap_for_an_overflow_does_not_change_the_inexact_flag() {
    let number = 0x7180_0001_0000_0000;
    let registers = [(0, number), (2, number)];
    // The exponent of the result is smaller by 192. The data-exception code is 28.
    let wanted = [(0, 0x4380_0002_0000_0000)];
    check("B317 0002", 0x2000_0000 | INEXACT, &registers, &wanted, 0x2008_2800);
}

#[test]
fn the_smallest_extended_result_can_be_odd() {
    // MXBR 0,1, with the rounding method that prepares for a shorter number
    let registers = [(0, 1), (1, 1)];
    check("B34C 0001", 7, &registers, &[(0, 0), (2, 1)], 0x0018_0007);
}

#[test]
fn integers_without_a_sign_cannot_be_negative() {
    // CLGDBR 1,0,2,0 with the number -2**70
    let (machine, _) = run::<ZArch>("B3AD 0012", &[], ALL, 0, &[(2, 0xC450_0000_0000_0000)]);
    assert_eq!(machine.cpu.register::<u64>(Register::new(1)), 0);
    assert_eq!(machine.cpu.psw.condition, 3);
    assert_eq!(machine.cpu.float_control.0, 0x0088_0000);
}

#[test]
fn a_subnormal_number_rounds_to_an_integer() {
    // CGEBR 1,7,2 rounds toward minus infinity.
    let (machine, _) = run::<ZArch>("B3A8 7012", &[], ALL, 0, &[(2, 0x8000_0001_0000_0000)]);
    assert_eq!(machine.cpu.register::<u64>(Register::new(1)), u64::MAX);
    assert_eq!(machine.cpu.float_control.0, INEXACT);
}

#[test]
fn a_division_to_an_integer_can_continue() {
    // DIEBR 0,4,2,0 divides 2**30 by 3. The quotient has more than 24 bits.
    let registers = [(0, 0x4E80_0000_0000_0000), (2, 0x4040_0000_0000_0000)];
    let (machine, _) = run::<ZArch>("B353 4002", &[], ALL, 0, &registers);
    assert_eq!(machine.cpu.psw.condition, 2);
    let quotient = f32::from_bits((machine.cpu.float_register(Register::new(4)) >> 32) as u32);
    let remainder = f32::from_bits((machine.cpu.float_register(Register::new(0)) >> 32) as u32);
    assert_eq!(quotient, 357_913_920.0);
    assert_eq!(f64::from(quotient) * 3.0 + f64::from(remainder), f64::from(1 << 30));
}

#[test]
fn formats_convert_in_the_two_directions() {
    let hexadecimal_one = 0x4110_0000_0000_0000;
    // THDR 0,2 and TBDR 0,0,2
    check("B359 0002", 0, &[(2, ONE)], &[(0, hexadecimal_one)], 0);
    check("B351 0002", 0, &[(2, hexadecimal_one)], &[(0, ONE)], 0);
    // THDER 0,2 with the smallest short number, 2**-149
    check("B358 0002", 0, &[(2, 1 << 32)], &[(0, 0x1B80_0000_0000_0000)], 0);
    // TBDR rounds to the nearest number with M3=4, and toward zero with M3=5.
    let many_digits = 0x41FF_FFFF_FFFF_FFFF;
    check("B351 4002", 0, &[(2, many_digits)], &[(0, 0x4030_0000_0000_0000)], 0);
    check("B351 5002", 0, &[(2, many_digits)], &[(0, 0x402F_FFFF_FFFF_FFFF)], 0);
}

#[test]
fn the_control_program_must_permit_the_instructions() {
    fn examine<A: Arch>() {
        let (machine, code) = run::<A>("B31A 0002", &[], 0, 0, &[(0, ONE), (2, ONE)]);
        assert_eq!(code, ProgramCode::DATA.0);
        assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [2]);
        assert_eq!(machine.cpu.float_control.0, 0);
        let (machine, code) = run::<A>("B31A 0002", &[], ALL, 0, &[(0, ONE), (2, ONE)]);
        assert_eq!(code, 0);
        assert_eq!(machine.cpu.float_register(Register::new(0)), 0x4000_0000_0000_0000);
    }
    examine::<Esa390>();
    examine::<ZArch>();
}

#[test]
fn the_masks_need_the_extension_facility() {
    let registers = [(2, THREE)];
    // LEDBR 0,5,2,0 and FIDBR 0,3,2
    for instruction in ["B344 5002", "B35F 3002"] {
        assert_eq!(run::<ZArch>(instruction, &[], ALL, 0, &registers).1, 0);
        let (_, code) = run::<ZArch>(instruction, &["float-extension"], ALL, 0, &registers);
        assert_eq!(code, ProgramCode::SPECIFICATION.0, "{instruction}");
    }
    // LEDBR with a mask that does not exist
    let (_, code) = run::<ZArch>("B344 8002", &[], ALL, 0, &registers);
    assert_eq!(code, ProgramCode::SPECIFICATION.0);
}
