// SPDX-License-Identifier: QPL-1.0

//! Tests of the decimal instructions. `hyperion.rs` contains more operands.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, FeatureSet, Psw, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, START, hex, running_psw};

/// The size of main storage.
const SIZE: u64 = 0x1_0000;
/// The address of the first operand, in register 2. The operand is in two blocks.
const FIRST: u64 = 0x4FFE;
/// The address of the second operand, in register 3. The operand is in two blocks.
const SECOND: u64 = 0x6FFF;

/// The result of one instruction.
struct Outcome {
    /// The bytes of the first operand, as hexadecimal digits.
    first: String,
    /// The condition code. It is zero after a program interruption.
    condition: u8,
    /// The program interruption code, or zero.
    code: u16,
    /// Register 1.
    mark: u64,
}

/// Runs one instruction.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `first`, `second`: the bytes of the operands, as hexadecimal digits.
/// - `mask`: the program mask.
fn run<A: Arch>(instruction: &str, first: &str, second: &str, mask: u8) -> Outcome {
    let mut machine = Machine::<A>::with_storage(&FeatureSet::default(), SIZE);
    machine.write_hex(FIRST, first);
    machine.write_hex(SECOND, second);
    machine.write_hex(START, instruction);
    machine.write(A::RESTART.new, &running_psw::<A>(START));
    for (number, value) in [(1, 0xFFFF_FFFF_u64), (2, FIRST), (3, SECOND)] {
        machine.cpu.set_register(Register::new(number), value);
    }
    machine.cpu.restart();
    machine.cpu.psw.program_mask = mask;
    machine.cpu.run(1);
    let bytes = machine.read(FIRST, hex(first).len());
    Outcome {
        first: bytes.iter().map(|byte| format!("{byte:02X}")).collect(),
        condition: machine.cpu.psw.condition,
        code: machine.take_codes().first().copied().unwrap_or(0),
        mark: machine.cpu.general_register(1),
    }
}

/// Runs one instruction in all architectures, and examines the first operand and the
/// condition code.
///
/// - `instruction`, `first`, `second`: see [`run`].
/// - `wanted`: the first operand and the condition code.
fn check(instruction: &str, first: &str, second: &str, wanted: (&str, u8)) {
    for outcome in [
        run::<S370>(instruction, first, second, 0),
        run::<Esa390>(instruction, first, second, 0),
        run::<ZArch>(instruction, first, second, 0),
    ] {
        assert_eq!(outcome.code, 0, "{instruction} {first} {second}");
        assert_eq!((outcome.first.as_str(), outcome.condition), wanted, "{instruction}");
    }
}

#[test]
fn add_and_subtract() {
    // AP 0(3,2),0(2,3)
    check("FA21 2000 3000", "99999C", "001D", ("99998C", 2));
    check("FA21 2000 3000", "00001C", "002D", ("00001D", 1));
    check("FA21 2000 3000", "99999C", "001C", ("00000C", 3));
    // A zero has a plus sign, and each plus sign changes to C.
    check("FA21 2000 3000", "00000D", "000D", ("00000C", 0));
    check("FA21 2000 3000", "00001F", "001B", ("00000C", 0));
    // SP 0(3,2),0(2,3)
    check("FB21 2000 3000", "99999D", "001A", ("00000D", 3));
    check("FB21 2000 3000", "00100A", "001E", ("00099C", 2));
    // ZAP 0(2,2),0(3,3). The first operand can contain incorrect digits.
    check("F812 2000 3000", "FFFF", "00123D", ("123D", 1));
    check("F812 2000 3000", "FFFF", "01000D", ("000D", 3));
}

#[test]
fn compare() {
    // CP 0(3,2),0(2,3)
    for (first, second, condition) in
        [("00000C", "000D", 0), ("00001D", "001C", 1), ("00002D", "001D", 1), ("00002F", "001C", 2)]
    {
        check("F921 2000 3000", first, second, (first, condition));
    }
}

#[test]
fn multiply_and_divide() {
    // MP 0(4,2),0(2,3). The sign of a zero can be minus.
    check("FC31 2000 3000", "0000999C", "999D", ("0998001D", 0));
    check("FC31 2000 3000", "0000000C", "999D", ("0000000D", 0));
    // DP 0(4,2),0(2,3)
    check("FD31 2000 3000", "0012345D", "123C", ("100D045D", 0));
    check("FD31 2000 3000", "0000000D", "123D", ("000C000D", 0));
}

#[test]
fn shift_and_round() {
    // SRP 0(3,2),count,rounding
    check("F020 2000 0002", "00123D", "00", ("12300D", 1));
    check("F020 2000 0003", "00123C", "00", ("23000C", 3));
    check("F025 2000 003F", "99995C", "00", ("10000C", 2));
    check("F024 2000 003F", "99995C", "00", ("09999C", 2));
    check("F025 2000 0020", "99995D", "00", ("00000C", 0));
}

#[test]
fn edit() {
    // ED 0(11,2),0(3): fill byte, digits, comma, significance starter, point, minus sign
    let pattern = "4020206B2020214B202060";
    check("DE0A 2000 3000", pattern, "0001234D", ("4040404040F1F24BF3F460", 1));
    check("DE0A 2000 3000", pattern, "0001234C", ("4040404040F1F24BF3F440", 2));
    check("DE0A 2000 3000", pattern, "0000000C", ("404040404040404BF0F040", 0));
    // ED 0(6,2),0(3): two numbers. The condition code is for the last one.
    check("DE06 2000 3000", "5C202022202060", "1C000D", ("5CF15C5C5C5C5C", 0));
}

#[test]
fn edit_marks_the_first_digit() {
    // EDMK 0(7,2),0(3)
    let (instruction, pattern) = ("DF06 2000 3000", "40202020202020");
    let mark = |second| run::<ZArch>(instruction, pattern, second, 0).mark;
    assert_eq!(mark("00123450"), FIRST + 3);
    assert_eq!(mark("00000000"), 0xFFFF_FFFF);
    // The instruction does not change the first byte in the 24-bit address mode.
    assert_eq!(run::<Esa390>(instruction, pattern, "00123450", 0).mark, FIRST + 3);
    assert_eq!(run::<S370>(instruction, pattern, "00123450", 0).mark, 0xFF00_0000 | (FIRST + 3));
}

#[test]
fn edit_reads_only_the_necessary_bytes() {
    // ED 0(4,2),X'FFFF'(0). Main storage ends after the source.
    let mut machine = Machine::<Esa390>::with_storage(&FeatureSet::default(), SIZE);
    for (pattern, code) in [("40202020 20", 1), ("40202020 2020", 5)] {
        machine.write_hex(0x800, pattern);
        machine.write(SIZE - 2, &[0x12, 0x34]);
        machine.cpu.set_register(Register::new(3), SIZE - 2);
        machine.run(&format!("DE{:02X} 0800 3000", hex(pattern).len() - 1));
        assert_eq!(machine.take_codes(), [code]);
    }
    // The second instruction did not change the pattern.
    assert_eq!(machine.read(0x800, 3), [0x40, 0x20, 0x20]);
}

#[test]
fn exceptions() {
    let all = Psw::DECIMAL_OVERFLOW;
    for (instruction, first, second, code) in [
        // The overflow of AP, and of SRP with a shift to the left.
        ("FA10 2000 3000", "999C", "1C", 10),
        ("F010 2000 0002", "123C", "", 10),
        // A digit or a sign is not valid.
        ("FA10 2000 3000", "0A0C", "1C", 7),
        ("F910 2000 3000", "000C", "19", 7),
        ("F01A 2000 0000", "000C", "", 7),
        ("DE02 2000 3000", "402020", "A0", 7),
        // MP: the first operand does not have sufficient zeros.
        ("FC21 2000 3000", "00100C", "001C", 7),
        // MP and DP: the second operand is too long.
        ("FC11 2000 3000", "000C", "001C", 6),
        ("FDF8 2000 3000", "000C", "001C", 6),
        // DP: the divisor is zero, or the quotient does not fit.
        ("FD20 2000 3000", "00001C", "0D", 11),
        ("FD20 2000 3000", "01000C", "1C", 11),
    ] {
        let outcome = run::<ZArch>(instruction, first, second, all);
        assert_eq!(outcome.code, code, "{instruction} {first} {second}");
        // Only an overflow lets the instruction complete.
        assert_eq!(outcome.first == first, code != 10, "{instruction} {first} {second}");
    }
}
