// SPDX-License-Identifier: QPL-1.0

//! Tests of the vector instructions. `hyperion.rs` contains more operands.

mod support;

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
    let mut features = FeatureSet::default();
    for name in off {
        features.set(name, false).unwrap();
    }
    let mut machine = Machine::<ZArch>::with_storage(&features, STORAGE);
    machine.write_hex(START, instruction);
    machine.write(0x1A0, &running_psw::<ZArch>(START));
    machine.cpu.set_register(Register::new(2), 0x5000_u64);
    machine.cpu.set_control_register(Register::new(0), control);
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
