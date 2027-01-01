// SPDX-License-Identifier: QPL-1.0

//! Tests of the vector instructions for packed decimal numbers and for neural networks. They
//! contain the cases in which Hyperion does not obey the architecture. `hyperion.rs` contains
//! more operands.

mod support;

use hh_cpu::ProgramCode;
use hh_cpu::format::Register;
use support::vector::{ON, execute, float_result, prepare, result, run};

/// Runs one instruction that sets the condition code. Returns the condition code and vector
/// register 1.
///
/// - `instruction`, `registers`: see [`run`].
fn condition(instruction: &str, registers: &[(u8, u128)]) -> (u8, u128) {
    let (machine, code) = run(instruction, &[], ON, registers);
    assert_eq!(code, 0, "{instruction}");
    (machine.cpu.psw.condition, result(instruction, registers))
}

/// Returns the program interruption code of an instruction, or zero.
///
/// - `instruction`, `off`, `registers`: see [`run`].
fn code(instruction: &str, off: &[&str], registers: &[(u8, u128)]) -> u16 {
    run(instruction, off, ON, registers).1
}

/// Makes the two registers that contain a zoned number.
///
/// - `bytes`: the last bytes of the number. The other bytes contain ones.
fn zoned(bytes: &[u8]) -> [(u8, u128); 2] {
    let mut number = [0xFF; 32];
    number[32 - bytes.len()..].copy_from_slice(bytes);
    let (halves, _) = number.as_chunks();
    [(1, u128::from_be_bytes(halves[0])), (2, u128::from_be_bytes(halves[1]))]
}

#[test]
fn the_sign_operations_use_the_sign_of_the_source() {
    // Hyperion uses the sign in vector register 1. VPSOP 2,3,31,..,1 does not change it.
    let operation = |control: u8, source: u128| {
        let registers = [(1, 0x1C), (3, source)];
        condition(&format!("E613 {control:02X}11 F05B"), &registers)
    };
    // Maintain, complement, always positive, always negative.
    assert_eq!(operation(0x00, 0x5D), (1, 0x5D));
    assert_eq!(operation(0x04, 0x5D), (2, 0x5C));
    assert_eq!(operation(0x0A, 0x5D), (2, 0x5F));
    assert_eq!(operation(0x0C, 0x5A), (1, 0x5D));
    // Zero is positive, but the program can permit a negative zero.
    assert_eq!(operation(0x04, 0x0C), (0, 0x0C));
    assert_eq!(operation(0x44, 0x0C), (0, 0x0D));
    // Keep the code of the sign.
    assert_eq!(operation(0x00, 0x5A), (2, 0x5C));
    assert_eq!(operation(0x10, 0x5A), (2, 0x5A));
}

#[test]
fn an_overflow_has_one_digit_or_more() {
    // VPSOP 1,2,16,128,1: 17 digits are one more than the result has. Hyperion does not find it.
    let digits = 0x0040_2028_6348_7092_427D_u128;
    assert_eq!(condition("E612 0011 005B", &[(2, digits)]), (3, digits & !(0xF << 68)));
    assert_eq!(condition("E612 0011 105B", &[(2, digits)]), (1, digits));
    // VSRP 1,2,31,50,1 and VSRP 1,2,31,-61,1: the shift moves all digits out of the number.
    let largest = 1 << 124 | 0xC;
    assert_eq!(condition("E612 3211 F059", &[(2, largest)]), (3, 0xC));
    assert_eq!(condition("E612 4311 F059", &[(2, largest)]), (0, 0xC));
}

#[test]
fn a_forced_sign_replaces_a_code_that_is_not_a_sign() {
    // VAP 1,2,3,31: the CPU does not examine the sign of the third operand.
    let registers = [(2, 0x51C), (3, 0x091)];
    assert_eq!(result("E612 3041 F071", &registers), 0x60C);
    assert_eq!(code("E612 3001 F071", &[], &registers), ProgramCode::DATA.0);
    // VDP 1,2,3,31
    assert_eq!(result("E612 3041 F07A", &[(2, 0x81C), (3, 0x092)]), 0x9C);
}

#[test]
fn a_binary_result_shows_each_overflow() {
    // VCVB 1,2,1: general register 1 receives the low bits.
    let binary = |instruction, off: &[&str], registers: &[_]| {
        let (machine, code) = run(instruction, off, ON, registers);
        assert_eq!(code, 0);
        (machine.cpu.psw.condition, machine.cpu.register::<u32>(Register::new(1)))
    };
    assert_eq!(binary("E612 0010 0050", &[], &[(2, 0x0429_4967_299C)]), (3, 3));
    assert_eq!(binary("E612 0010 0050", &[], &[(2, 0x0214_7483_648D)]), (0, 1 << 31));
    assert_eq!(binary("E612 0010 0050", &[], &[(2, 0x0214_7483_648C)]), (3, 1 << 31));
    assert_eq!(binary("E612 0030 0050", &[], &[(2, 0x0214_7483_648D)]), (0, 1 << 31));
    // A negative zero is not an overflow.
    assert_eq!(binary("E612 0010 0050", &[], &[(2, 0xD)]), (0, 0));
    // The third enhancement can write zero if there is an overflow.
    let with_zero = "E612 0014 0050";
    assert_eq!(binary(with_zero, &[], &[(2, 0x0429_4967_299C)]), (3, 0));
    let old = ["vector-packed-decimal-enhancements-3"];
    assert_eq!(binary(with_zero, &old, &[(2, 0x0429_4967_299C)]), (3, 3));
}

#[test]
fn a_decimal_result_of_zero_is_positive() {
    // VCVDQ 1,2,2,1: the result has only the last two digits.
    assert_eq!(condition("E612 0010 204A", &[(2, -100_i128 as u128)]), (3, 0x0C));
    assert_eq!(condition("E612 0010 304A", &[(2, -100_i128 as u128)]), (0, 0x100D));
}

#[test]
fn the_zoned_test_examines_all_digits() {
    // VTZ 1,2,..
    let test = |control: u16, bytes: &[u8]| {
        condition(&format!("E601 2{:03X} {:X}07F", control >> 4, control & 0xF), &zoned(bytes)).0
    };
    // The sign is in the last byte. The digits are not valid, the sign is not valid, or both.
    assert_eq!(test(0x0343, &[0xF1, 0xF2, 0xC3]), 0);
    assert_eq!(test(0x0343, &[0xC1, 0xF2, 0xD3]), 2);
    assert_eq!(test(0x0343, &[0xF1, 0xF2, 0xF3]), 1);
    assert_eq!(test(0x0343, &[0xF1, 0x02, 0xFF]), 3);
    // A zero can have only a plus sign.
    assert_eq!(test(0x0362, &[0xF0, 0xD0]), 1);
    assert_eq!(test(0x0362, &[0xF1, 0xD0]), 0);
    // The last two bytes must not be spaces.
    assert_eq!(test(0x0244, &[0x40, 0x40, 0xF0, 0xC0]), 0);
    assert_eq!(test(0x0244, &[0x40, 0x40, 0x40, 0xC0]), 2);
    // The sign is in the first byte.
    assert_eq!(test(0x2042, &[0xC1, 0xF2]), 0);
    assert_eq!(test(0x2042, &[0xF1, 0xF2]), 1);
    // The sign has its own byte, at the end or at the start.
    assert_eq!(test(0x4062, &[0xF0, 0xF1, 0x60]), 0);
    assert_eq!(test(0x4062, &[0xF0, 0xF0, 0x60]), 1);
    assert_eq!(test(0x4062, &[0xC0, 0xF0, 0x4E]), 2);
    assert_eq!(test(0x6062, &[0x4E, 0xF0, 0xF1]), 0);
    assert_eq!(test(0x6062, &[0xF0, 0xF0, 0xF1]), 1);
    // There must be a digit.
    assert_eq!(code("E601 2004 007F", &[], &[]), ProgramCode::SPECIFICATION.0);
}

#[test]
fn the_decimal_test_can_ignore_digits() {
    // VTP 1,..
    let test = |control: u16, number: u128| {
        let instruction = format!("E601 0{:03X} {:X}05F", control >> 4, control & 0xF);
        condition(&instruction, &[(1, number)]).0
    };
    assert_eq!(test(0, 0x12C), 0);
    assert_eq!(test(0, 0x12 << 4), 1);
    assert_eq!(test(0, 0x1A << 4 | 0xB), 2);
    // Examine two digits. The digit before them can be necessary to be zero.
    assert_eq!(test(0x8002, 0xA12C), 0);
    assert_eq!(test(0xC002, 0xA12C), 2);
    assert_eq!(test(0xC002, 0xA012C), 0);
    // A zero must be positive.
    assert_eq!(test(0x8022, 0x100D), 1);
    assert_eq!(test(0x8023, 0x100D), 0);
}

#[test]
fn conversions_from_hexadecimal_numbers_are_exact() {
    // VCSPH 1,2,3,..: 5F.79AF... multiplied by 16^-16 and by 10^30.
    let small = [(2, 0x3E00_0000_0000_005F_79AF_2F4E_8EE9_3FEE), (3, 30 << 64)];
    assert_eq!(result("E612 3000 007D", &small), 0x0051_8705_7142_072C);
    // 16^62 has more digits than the result.
    let large = [(2, 0x7F10 << 112)];
    assert_eq!(result("E612 3000 007D", &large), 0x7600_1584_5327_9131_1875_3091_0662_656C);
    // One half, with and without rounding.
    let half = [(2, 0xC080 << 112)];
    assert_eq!(result("E612 3000 007D", &half), 0x0D);
    assert_eq!(result("E612 3010 007D", &half), 0x1D);
}

#[test]
fn newer_facilities_add_controls() {
    let first = ["vector-packed-decimal-enhancements-1"];
    let others = ["vector-packed-decimal-enhancements-3", "vector-packed-decimal-enhancements-2"];
    let old: Vec<_> = others.into_iter().chain(first).collect();
    let registers = [(2, 0x1C), (3, 0x1C)];
    // VAP 1,2,3,31+128
    assert_eq!(code("E612 3009 F071", &old, &registers), ProgramCode::SPECIFICATION.0);
    assert_eq!(code("E612 3009 F071", &others, &registers), 0);
    // VCLZDP 1,2,0 and VTZ 1,2,1
    assert_eq!(code("E612 0000 0051", &others, &registers), ProgramCode::OPERATION.0);
    assert_eq!(code("E601 2000 107F", &others, &registers), ProgramCode::OPERATION.0);
    // Some bits of the immediate byte must be zero, and the result must have a digit.
    for instruction in ["E612 3005 F071", "E612 3000 0071"] {
        assert_eq!(code(instruction, &[], &registers), ProgramCode::SPECIFICATION.0);
    }
}

#[test]
fn neural_network_conversions_report_the_source_element() {
    // VCLFNL 1,2,2,0: element 5 is a NaN.
    let nan = [(1, 7), (2, 0x3E00_7FFF_3E00_0000)];
    let quiet = 0x3F80_0000_7FC0_0000_3F80_0000_0000_0000;
    assert_eq!(float_result("E612 0000 205E", 0, &nan), (quiet, 0x0080_0000, 0));
    assert_eq!(float_result("E612 0000 205E", 0x8000_0000, &nan), (7, 0x8000_5100, 0x51));
    // VCRNF 1,2,3,0,2: element 4 is too large. Hyperion makes a NaN.
    let large = [(1, 7), (2, 0), (3, 0x4FFF_A000 << 96)];
    assert_eq!(float_result("E612 3002 0075", 0, &large), (0x7FFE << 48, 0x0020_0000, 0));
    assert_eq!(float_result("E612 3002 0075", 0x2000_0000, &large), (7, 0x2000_4300, 0x43));
    // VCRNF 1,2,3,0,3: the CPU does not have this data type.
    assert_eq!(float_result("E612 3003 0075", 0, &large), (7, 0x0008_0000, 0));
    assert_eq!(float_result("E612 3003 0075", 0x0800_0000, &large), (7, 0x0800_0500, 0x05));
}

#[test]
fn a_program_can_ask_for_the_neural_network_functions() {
    let assist = |function: u64, address: u64| {
        let mut machine = prepare("B93B 0000", &[], ON);
        machine.cpu.set_register(Register::new(0), function);
        machine.cpu.set_register(Register::new(1), address);
        let code = execute(&mut machine);
        (machine, code)
    };
    let (machine, code) = assist(0, 0x3000);
    assert_eq!((code, machine.cpu.psw.condition), (0, 0));
    let block = machine.read(0x3000, 256);
    let ones: Vec<_> = (0..256).filter(|&byte| block[byte] != 0).collect();
    assert_eq!(ones, [0, 48, 72]);
    assert_eq!([block[0], block[48], block[72]], [0x80, 0x80, 0x60]);
    // NNPA-ADD
    let (machine, code) = assist(0x1234_0010, 0x3000);
    assert_eq!((code, machine.cpu.psw.condition), (0, 1));
    assert_eq!(machine.cpu.register::<u64>(Register::new(0)), 0x0002_0000_1234_0010);
    assert_eq!(assist(0, 0x3004).1, ProgramCode::SPECIFICATION.0);
}
