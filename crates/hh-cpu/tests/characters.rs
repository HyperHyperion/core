// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions that convert, translate and find characters.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, FeatureSet, ZArch};
use hh_processor::Processor;
use support::Machine;

/// The size of main storage.
const SIZE: u64 = 0x8_0000;
/// The address of the target operand. It is not on a block boundary.
const TARGET: u64 = 0x5_0FFD;
/// The address of the source operand. It is not on a block boundary.
const SOURCE: u64 = 0x3_0FFF;
/// The address of the translation table.
const TABLE: u64 = 0x1_0000;

/// Runs one instruction until it does not set condition code 3. Registers 2 and 3
/// contain the address and length of the target, and registers 4 and 5 those of the
/// source. It returns the machine and the condition code.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `registers`: the values of the registers, from register 0.
/// - `data`: bytes, and the addresses for them.
fn run(instruction: &str, registers: [u64; 6], data: &[(u64, &[u8])]) -> (Machine<ZArch>, u8) {
    let mut machine = Machine::with_storage(&FeatureSet::default(), SIZE);
    for &(address, bytes) in data {
        machine.write(address, bytes);
    }
    for (number, value) in (0..).zip(registers) {
        machine.cpu.set_register(Register::new(number), value);
    }
    // Instruction; BRC 1,*-4
    machine.run(&format!("{instruction} A714 FFFE"));
    // The program ends with a program interruption.
    let condition = machine.read(ZArch::PROGRAM.old, 3)[2] >> 4 & 3;
    (machine, condition)
}

/// Returns the values of registers 2 to 5.
fn operands(machine: &Machine<ZArch>) -> [u64; 4] {
    [2, 3, 4, 5].map(|number| machine.cpu.general_register(number))
}

#[test]
fn long_texts_go_across_blocks_of_storage() {
    let text = "Großrechner, メインフレーム, 😀, and a plain part of the text. ".repeat(200);
    let utf8 = text.as_bytes().to_vec();
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let utf32: Vec<u8> = text.chars().flat_map(|c| u32::from(c).to_be_bytes()).collect();
    for (instruction, source, target) in [
        ("B2A7 1024", &utf8, &utf16),
        ("B9B0 1024", &utf8, &utf32),
        ("B2A6 1024", &utf16, &utf8),
        ("B9B1 1024", &utf16, &utf32),
        ("B9B2 0024", &utf32, &utf8),
        ("B9B3 0024", &utf32, &utf16),
    ] {
        let length = target.len() as u64;
        let registers = [0, 0, TARGET, length + 7, SOURCE, source.len() as u64];
        let (machine, condition) = run(instruction, registers, &[(SOURCE, source)]);
        assert_eq!(condition, 0, "{instruction}");
        let end = [TARGET + length, 7, SOURCE + source.len() as u64, 0];
        assert_eq!(operands(&machine), end, "{instruction}");
        assert!(machine.read(TARGET, target.len()) == *target, "{instruction}");
    }
}

#[test]
fn a_conversion_reads_the_next_block_only_if_necessary() {
    // The target has space for two characters. Main storage ends after the second
    // character, or in the middle of it.
    for (last, code, remaining) in [(b"ab", 1, 8), (b"a\xC3", 5, 9)] {
        let start = SIZE - 2;
        let (machine, _) = run("B2A7 0024", [0, 0, TARGET, 4, start, 10], &[(start, last)]);
        assert_eq!(machine.take_codes()[0], code);
        assert_eq!(operands(&machine)[3], remaining);
    }
}

#[test]
fn the_mask_turns_on_the_examination_of_surrogates() {
    let pair = [0xD8, 0x01, 0x12, 0x34];
    for (instruction, condition, remaining) in [("B9B1 0024", 0, 0), ("B9B1 1024", 2, 4)] {
        let (machine, actual) = run(instruction, [0, 0, TARGET, 8, SOURCE, 4], &[(SOURCE, &pair)]);
        assert_eq!((actual, operands(&machine)[3]), (condition, remaining));
    }
}

/// Makes operand bytes that do not have a simple pattern.
///
/// - `length`: the number of bytes.
fn pattern(length: u64) -> Vec<u8> {
    (0..length).map(|index| (index * index / 7 % 251) as u8).collect()
}

/// Reads a character of one or two bytes.
///
/// - `bytes`: the characters.
/// - `size`: the number of bytes in a character.
/// - `index`: the number of the character.
fn element(bytes: &[u8], size: usize, index: usize) -> u64 {
    bytes[index * size..][..size].iter().fold(0, |value, &byte| value << 8 | u64::from(byte))
}

#[test]
fn translation_between_character_sizes() {
    let table: Vec<u8> = (0..0x2_0000u64).map(|index| (index * 31 / 5) as u8 | 1).collect();
    let source = pattern(6000);
    for (instruction, from, to) in
        [("B993 0024", 1, 1), ("B992 0024", 1, 2), ("B991 0024", 2, 1), ("B990 0024", 2, 2)]
    {
        let count = source.len() / from;
        let expected: Vec<u8> = (0..count)
            .flat_map(|index| {
                let entry = element(&source, from, index) as usize * to;
                table[entry..entry + to].to_vec()
            })
            .collect();
        let data = [(SOURCE, &source[..]), (TABLE, &table[..])];
        // No element is equal to the test character. The CPU ignores the low bits of the
        // table address.
        let registers = [0, TABLE + 7, TARGET, 6000, SOURCE, 0];
        let (machine, condition) = run(instruction, registers, &data);
        assert_eq!(condition, 0, "{instruction}");
        assert!(machine.read(TARGET, expected.len()) == expected, "{instruction}");
        let end = [TARGET + expected.len() as u64, 0, SOURCE + 6000, 0];
        assert_eq!(operands(&machine), end, "{instruction}");

        // Stop before the first result that is equal to the test character. The mask turns
        // this off.
        let test = element(&expected, to, count - 1);
        let first = (0..count).find(|&index| element(&expected, to, index) == test).unwrap();
        let registers = [test, TABLE, TARGET, 6000, SOURCE, 0];
        let (machine, condition) = run(instruction, registers, &data);
        assert_eq!(condition, 1, "{instruction}");
        assert_eq!(operands(&machine)[0], TARGET + (first * to) as u64, "{instruction}");
        let (_, condition) = run(&instruction.replace(" 0", " 1"), registers, &data);
        assert_eq!(condition, 0, "{instruction}");
    }
}

#[test]
fn a_search_with_a_table_agrees_with_a_simple_loop() {
    let source = pattern(9000);
    for mask in (0..16).step_by(2) {
        let [size, to] = [8, 4].map(|bit| if mask & bit != 0 { 2 } else { 1 });
        let has_limit = mask & 2 != 0;
        let count = source.len() / size;
        for wanted in [0, count / 3, count - 1] {
            // Only one character selects an element that is not zero.
            let argument = element(&source, size, wanted);
            if has_limit && argument > 255 {
                continue;
            }
            let mut table = vec![0; 0x2_0000];
            table[argument as usize * to + to - 1] = 0x77;
            let data = [(SOURCE, &source[..]), (TABLE, &table[..])];
            let is_found = |&index: &usize| element(&source, size, index) == argument;

            let first = (0..count).find(is_found).unwrap() * size;
            let (machine, condition) =
                run(&format!("B9BF {mask:X}024"), [0, TABLE, SOURCE, 9000, u64::MAX, 0], &data);
            let end = [SOURCE + first as u64, 9000 - first as u64, 0x77, 0];
            assert_eq!((operands(&machine), condition), (end, 1), "mask {mask:X}");

            let last = (0..count).rfind(is_found).unwrap() * size;
            let start = SOURCE + 9000 - size as u64;
            let (machine, condition) =
                run(&format!("B9BD {mask:X}024"), [0, TABLE, start, 9000, u64::MAX, 0], &data);
            let end = [SOURCE + last as u64, (last + size) as u64, 0x77, 0];
            assert_eq!((operands(&machine), condition), (end, 1), "mask {mask:X}");
        }
    }
}

#[test]
fn a_reverse_search_keeps_the_high_bit_of_the_register() {
    let mut machine = Machine::<Esa390>::new();
    let mut features = FeatureSet::<Esa390>::default();
    features.set("extended-translation-3", true).unwrap();
    machine.cpu.set_instructions(features.build().unwrap().into());
    machine.write_hex(0x800, "0102 0300");
    machine.write_hex(0x900, "0000 AA00");
    // L 1,0x80C; LR 3,1; TRTR 0x803(4),0x900; IPM 4; TRT 0x800(3),0x900; IPM 5
    machine.write_hex(0x80C, "FFFF FFFF");
    machine.run("5810 080C D003 0803 0900 1831 B222 0040 DD02 0800 0900 B222 0050");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!((machine.gr(3), machine.gr(4) >> 28), (0x8000_0801, 1));
    assert_eq!((machine.gr(1), machine.gr(2) & 0xFF, machine.gr(5) >> 28), (0x801, 0xAA, 1));
}

#[test]
fn a_string_search_stops_after_one_part() {
    let mut text = [0x00, 0x41].repeat(5000);
    // The bytes 00 42 that are not at the start of a character do not count.
    text[4001] = 0;
    text[4002] = 0x42;
    text[9001] = 0x42;
    let end = SOURCE + text.len() as u64;
    for (character, condition, place) in [(0x42, 1, SOURCE + 9000), (0x43, 2, end - 1)] {
        // If the end is in the middle of a character, the CPU examines the character.
        let registers = [character, 0, end - 1, 0, SOURCE, 0];
        let (machine, actual) = run("B9BE 0024", registers, &[(SOURCE, &text)]);
        assert_eq!((actual, machine.cpu.general_register(2)), (condition, place));
    }
    let (machine, _) = run("B9BE 0024", [0x1_0000, 0, end, 0, SOURCE, 0], &[]);
    assert_eq!(machine.take_codes(), [6]);
}
