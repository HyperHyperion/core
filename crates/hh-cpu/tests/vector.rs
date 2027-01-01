// SPDX-License-Identifier: QPL-1.0

//! Tests of the vector instructions. `hyperion.rs` contains more operands.

mod support;

use hh_cpu::float::FloatControl;
use hh_cpu::format::{Register, VectorRegister};
use hh_cpu::vector::Vector;
use hh_cpu::{Cr0, FeatureSet, ProgramCode, ZArch};
use hh_processor::Processor;
use support::{Machine, START, running_psw};

/// The place of the data-exception code and of the vector-exception code.
const DATA_CODE: u64 = 0x93;
/// The bits in control register 0 that permit the vector registers.
const ON: u64 = Cr0::VECTOR | Cr0::ALL_FLOAT_REGISTERS;
/// The size of main storage.
const STORAGE: u64 = 0x1_0000;

/// Runs one instruction. General register 2 contains 0x5000.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `off`: the features that are off.
/// - `control`: control register 0.
/// - `registers`: the numbers and the contents of the vector registers.
/// - returns: the machine, and the program interruption code or zero.
fn run(
    instruction: &str,
    off: &[&str],
    control: u64,
    registers: &[(u8, u128)],
) -> (Machine<ZArch>, u16) {
    run_float(instruction, off, control, 0, registers)
}

/// Does the work of [`run`], and sets the floating-point-control register.
///
/// - `float_control`: the floating-point-control register.
fn run_float(
    instruction: &str,
    off: &[&str],
    control: u64,
    float_control: u32,
    registers: &[(u8, u128)],
) -> (Machine<ZArch>, u16) {
    let mut features = FeatureSet::default();
    for name in off {
        features.set(name, false).unwrap();
    }
    let mut machine = Machine::<ZArch>::with_storage(&features, STORAGE);
    machine.write_hex(START, instruction);
    machine.write(0x1A0, &running_psw::<ZArch>(START));
    machine.cpu.set_register(Register::new(2), 0x5000_u64);
    machine.cpu.set_control_register(Register::new(0), control);
    machine.cpu.float_control = FloatControl(float_control);
    for &(number, value) in registers {
        machine.cpu.set_vector(VectorRegister::new(number), Vector::from_bits(value));
    }
    machine.cpu.restart();
    machine.cpu.run(1);
    let code = machine.take_codes().first().copied().unwrap_or(0);
    (machine, code)
}

/// Runs one instruction with the vector registers on, and returns vector register 1.
///
/// - `instruction`, `registers`: see [`run`].
fn result(instruction: &str, registers: &[(u8, u128)]) -> u128 {
    let (machine, code) = run(instruction, &[], ON, registers);
    assert_eq!(code, 0, "{instruction}");
    machine.cpu.vector(VectorRegister::new(1)).bits()
}

#[test]
fn a_bit_in_control_register_0_permits_the_registers() {
    // VLR 1,2
    let (machine, code) = run("E712 0000 0056", &[], 0, &[]);
    assert_eq!(code, ProgramCode::DATA.0);
    assert_eq!(machine.read(DATA_CODE, 1), [0xFE]);
    // The bit has no effect if the program is not permitted to use all float registers.
    assert_eq!(run("E712 0000 0056", &[], Cr0::VECTOR, &[]).1, ProgramCode::DATA.0);
    // LCBB 1,0(2),0 does not use a vector register.
    assert_eq!(run("E710 2000 0027", &[], 0, &[]).1, 0);
}

#[test]
fn the_left_halves_of_registers_0_to_15_are_the_float_registers() {
    // LDR 1,3
    let (machine, _) = run("2813", &[], ON, &[(1, 7), (3, 5 << 64 | 6)]);
    assert_eq!(machine.cpu.vector(VectorRegister::new(1)).bits(), 5 << 64 | 7);
    assert_eq!(machine.cpu.float_register(Register::new(3)), 5);
}

#[test]
fn multiplication_of_quadwords_keeps_all_carries() {
    // Hyperion loses a carry for these operands.
    let (a, b) = (0x18, 0x2563_BECC_BE87_F513_AA2A_2791_7A27_4D3B);
    // VMLH 1,2,3,4; VMH 1,2,3,4; VMALH 1,2,3,4,4
    for instruction in ["E712 3000 40A1", "E712 3000 40A3", "E712 3400 40A9"] {
        assert_eq!(result(instruction, &[(2, a), (3, b)]), 3, "{instruction}");
    }
    // A negative number, and the largest sums.
    assert_eq!(result("E712 3000 40A3", &[(2, u128::MAX), (3, 1)]), u128::MAX);
    let ones = [(2, u128::MAX), (3, u128::MAX), (4, u128::MAX)];
    assert_eq!(result("E712 3400 40A9", &ones), u128::MAX);
}

#[test]
fn the_average_has_no_overflow() {
    // Hyperion gives a result with an incorrect sign for these operands.
    let limits = [(2, 0x7FFF_FFFF_u128), (3, 0x7FFF_FFFD)];
    assert_eq!(result("E712 3000 20F2", &limits), 0x7FFF_FFFE); // VAVGF 1,2,3
    let signs = [(2, 1 << 127), (3, u128::MAX >> 1)];
    assert_eq!(result("E712 3000 40F2", &signs), 0); // VAVGQ 1,2,3
    assert_eq!(result("E712 3000 40F0", &signs), 1 << 127); // VAVGLQ 1,2,3
}

#[test]
fn larger_elements_need_a_newer_facility() {
    let old = ["vector-enhancements-3"];
    // VMLHQ 1,2,3; VAVGQ 1,2,3; VCEQQ 1,2,3
    for instruction in ["E712 3000 40A1", "E712 3000 40F2", "E712 3000 40F8"] {
        let code = run(instruction, &old, ON, &[]).1;
        assert_eq!(code, ProgramCode::SPECIFICATION.0, "{instruction}");
    }
    // VAQ 1,2,3
    assert_eq!(run("E712 3000 40F3", &old, ON, &[]).1, 0);
}

#[test]
fn division_reports_the_element_with_the_error() {
    // VDLF 1,2,3: elements 0 to 3 of the divisor are 1, 1, 0 and 0.
    let divisor = (3, (1_u128 << 96) | (1 << 64));
    let (machine, code) = run("E712 3000 20B0", &[], ON, &[(1, 9), (2, 5), divisor]);
    assert_eq!(code, ProgramCode::VECTOR_PROCESSING.0);
    // The number of the element, and then the code for an integer division.
    assert_eq!(machine.read(DATA_CODE, 1), [0x28]);
    assert_eq!(machine.cpu.vector(VectorRegister::new(1)).bits(), 9);
}

#[test]
fn an_access_exception_changes_no_register() {
    let value = 0x1234;
    // VL 1,x(2); VLM 1,4,x(2); VLLEZG 1,x(2): the operand is after the end of storage.
    for instruction in ["E710 2FFF 0F06", "E714 2FF0 0F36", "E710 2FFF 3F04"] {
        let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), STORAGE);
        machine.write_hex(START, instruction);
        machine.write(0x1A0, &running_psw::<ZArch>(START));
        machine.cpu.set_register(Register::new(2), STORAGE - 0xFFF - 1);
        machine.cpu.set_control_register(Register::new(0), ON);
        machine.cpu.set_vector(VectorRegister::new(1), Vector::from_bits(value));
        machine.cpu.restart();
        machine.cpu.run(1);
        assert_eq!(machine.take_codes(), [ProgramCode::ADDRESSING.0], "{instruction}");
        let register = machine.cpu.vector(VectorRegister::new(1));
        assert_eq!(register.bits(), value, "{instruction}");
    }
}

#[test]
fn load_to_boundary_stops_at_the_boundary() {
    let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), STORAGE);
    machine.cpu.set_control_register(Register::new(0), ON);
    machine.write(0x103C, &[1; 8]);
    machine.cpu.set_register(Register::new(2), 0x103C_u64);
    // VLBB 1,0(2),0; LCBB 3,0(2),0; IPM 4
    machine.run("E710 2000 0007 E730 2000 0027 B222 0040");
    assert_eq!(machine.cpu.vector(VectorRegister::new(1)).bits(), 0x0101_0101 << 96);
    assert_eq!((machine.gr(3), machine.gr(4) >> 28), (4, 3));
}

#[test]
fn string_search_continues_in_the_next_vector() {
    let text = u128::from_be_bytes(*b"a short text, an");
    let pattern = u128::from_be_bytes(*b"and\0\0\0\0\0\0\0\0\0\0\0\0\0");
    let length = (4, 3 << 64);
    // VSTRSB 1,2,3,4
    let (machine, code) = run("E712 3000 408B", &[], ON, &[(2, text), (3, pattern), length]);
    assert_eq!(code, 0);
    assert_eq!(machine.cpu.vector(VectorRegister::new(1)).bits(), 14 << 64);
    assert_eq!(machine.cpu.psw.condition, 3);
}

/// Runs one floating-point instruction. Returns vector register 1, the
/// floating-point-control register, and the vector-exception code or zero.
///
/// - `instruction`, `registers`: see [`run`].
/// - `control`: the floating-point-control register.
fn float_result(instruction: &str, control: u32, registers: &[(u8, u128)]) -> (u128, u32, u8) {
    let (machine, code) = run_float(instruction, &[], ON, control, registers);
    assert!(code == 0 || code == ProgramCode::VECTOR_PROCESSING.0, "{instruction}");
    let exception = if code == 0 { 0 } else { machine.read(DATA_CODE, 1)[0] };
    let result = machine.cpu.vector(VectorRegister::new(1)).bits();
    (result, machine.cpu.float_control.0, exception)
}

/// Makes a vector from two long numbers.
///
/// - `numbers`: the numbers.
fn long([a, b]: [f64; 2]) -> u128 {
    u128::from(a.to_bits()) << 64 | u128::from(b.to_bits())
}

#[test]
fn a_float_exception_in_one_element_changes_nothing() {
    let old = (1, 7);
    let operands = [old, (2, long([1.0, 1.0])), (3, long([3.0, 0.0]))];
    // VFDDB 1,2,3: element 0 is inexact, and element 1 is a division by zero.
    let divide = |control| float_result("E712 3000 30E5", control, &operands);
    assert_eq!(divide(0), (long([1.0 / 3.0, f64::INFINITY]), 0x0048_0000, 0));
    // The program wants an interruption for the division by zero. Hyperion also sets the flag
    // for the inexact result of element 0.
    assert_eq!(divide(0x4000_0000), (7, 0x4000_1200, 0x12));
    // Element 0 has priority.
    assert_eq!(divide(0x4800_0000), (7, 0x4800_0500, 0x05));
}

#[test]
fn a_single_operation_uses_only_element_0() {
    let operands = [(1, 7), (2, long([1.5, 1.0])), (3, long([0.5, f64::NAN]))];
    // WFADB 1,2,3
    assert_eq!(float_result("E712 3008 30E3", 0, &operands), (long([2.0, 0.0]) | 7, 0, 0));
}

#[test]
fn negative_products_are_rounded_before_the_change_of_the_sign() {
    // WFNMADB 1,2,3,4 with the rounding method "toward plus"
    let operands = [(2, long([1.0, 0.0])), (3, long([1.0, 0.0])), (4, long([1e-30, 0.0]))];
    let (result, ..) = float_result("E712 3308 409F", 2, &operands);
    assert_eq!((result >> 64) as u64, (-1.0_f64).to_bits() + 1);
}

#[test]
fn a_signaling_comparison_reports_a_quiet_nan() {
    let operands = [(1, long([1.0, 0.0])), (2, long([f64::NAN, 0.0]))];
    // WFCDB 1,2; WFKDB 1,2. Hyperion does not set the flag.
    assert_eq!(float_result("E712 0000 30CB", 0, &operands).1, 0);
    assert_eq!(float_result("E712 0000 30CA", 0, &operands).1, 0x0080_0000);
    assert_eq!(float_result("E712 0000 30CA", 0x8000_0000, &operands).2, 0x01);
}

#[test]
fn conversions_to_integers_use_the_rounding_method_of_the_instruction() {
    let operands = [(2, long([2.5, -0.1]))];
    // The last operand of VCGDB 1,2,0,M5 selects the rounding method. Hyperion uses M3.
    for (instruction, results) in [
        ("E712 0010 30C2", [3, 0]),        // To nearest, away from zero.
        ("E712 0040 30C2", [2, 0]),        // To nearest, even.
        ("E712 0060 30C2", [3, 0]),        // Toward plus.
        ("E712 0070 30C2", [2, u64::MAX]), // Toward minus.
    ] {
        let expected = u128::from(results[0]) << 64 | u128::from(results[1]);
        assert_eq!(float_result(instruction, 0, &operands).0, expected, "{instruction}");
    }
    // VCLGDB 1,2,0,5: a number that is too small gives zero.
    let limits = [(2, long([-5.0, 1e30]))];
    assert_eq!(float_result("E712 0050 30C0", 0, &limits), (u64::MAX.into(), 0x0088_0000, 0));
}

#[test]
fn maximum_and_minimum_have_the_rules_of_each_language() {
    const INVALID: u32 = 0x0080_0000;
    let nan = f64::NAN;
    let signaling = f64::from_bits(0x7FF0_0000_0000_0001);
    let quieted = f64::from_bits(0x7FF8_0000_0000_0001);
    // `M6`, the operands, the maximum, the minimum, and the flags.
    for (mask, [a, b], maximum, minimum, flags) in [
        // IEEE: a quiet NaN is a missing number, and minus zero is less than plus zero.
        (0, [nan, 1.0], 1.0, 1.0, 0),
        (0, [1.0, signaling], quieted, quieted, INVALID),
        (0, [-0.0, 0.0], 0.0, -0.0, 0),
        // Java: the result is the NaN.
        (1, [1.0, nan], nan, nan, 0),
        // The C macro gives the second operand, if the condition is false.
        (2, [nan, 1.0], 1.0, 1.0, INVALID),
        (2, [0.0, -0.0], -0.0, -0.0, 0),
        // C++ gives the first operand, if the condition is false.
        (3, [nan, 1.0], nan, nan, INVALID),
        (3, [-0.0, 0.0], -0.0, -0.0, 0),
        (3, [-1.0, -0.0], -0.0, -1.0, 0),
        // The C function gives the signaling NaN without a change.
        (4, [signaling, 1.0], 1.0, 1.0, INVALID),
        (4, [1.0, signaling], 1.0, 1.0, INVALID),
        // The magnitudes. Hyperion does not ignore the signs of two finite numbers.
        (8, [-5.0, 3.0], -5.0, 3.0, 0),
        (8, [-3.0, 3.0], 3.0, -3.0, 0),
        // The result of the other methods has a plus sign. Hyperion keeps the sign.
        (9, [-5.0, 3.0], 5.0, 3.0, 0),
        (12, [-nan, -2.0], 2.0, 2.0, 0),
    ] {
        for (code, expected) in [("EF", maximum), ("EE", minimum)] {
            let instruction = format!("E712 30{mask:X}8 30{code}"); // WFMAXDB or WFMINDB 1,2,3,M6
            let operands = [(2, long([a, 0.0])), (3, long([b, 0.0]))];
            let (result, control, _) = float_result(&instruction, 0, &operands);
            let message = format!("{instruction}: {a:?} {b:?}");
            assert_eq!((result >> 64) as u64, expected.to_bits(), "{message}");
            assert_eq!(control, flags, "{message}");
        }
    }
}

#[test]
fn short_and_extended_numbers_need_a_newer_facility() {
    let old = ["vector-enhancements-3", "vector-enhancements-2", "vector-enhancements-1"];
    // VFASB 1,2,3; WFAXB 1,2,3; VCEFB 1,2,0,0
    for instruction in ["E712 3000 20E3", "E712 3008 40E3", "E712 0000 20C3"] {
        assert_eq!(run(instruction, &old, ON, &[]).1, ProgramCode::SPECIFICATION.0);
        assert_eq!(run(instruction, &[], ON, &[]).1, 0);
    }
    // VFADB 1,2,3; VFMAXDB 1,2,3,0
    assert_eq!(run("E712 3000 30E3", &old, ON, &[]).1, 0);
    assert_eq!(run("E712 3000 30EF", &old, ON, &[]).1, ProgramCode::OPERATION.0);
}
