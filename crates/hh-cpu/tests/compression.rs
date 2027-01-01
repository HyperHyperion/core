// SPDX-License-Identifier: QPL-1.0

//! Tests of the `CMPSC` instruction.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, FeatureSet, ZArch};
use hh_processor::Processor;
use support::Machine;

/// The size of main storage.
const SIZE: u64 = 0x8_0000;
/// The address of the compression dictionary. The expansion dictionary comes after it.
const DICTIONARY: u64 = 0x1_0000;
/// The address of the uncompressed text. It is not on a block boundary.
const TEXT: u64 = 0x2_0FFD;
/// The address of the symbols.
const SYMBOLS: u64 = 0x4_0FFF;
/// The address of the expanded text.
const EXPANDED: u64 = 0x6_0FFE;
/// The symbol size 1 in register 0. A symbol has 9 bits, and a dictionary 512 entries.
const SIZE_1: u64 = 0x1000;
/// The options in register 0.
const EXPAND: u64 = 0x100;
const LONG_SIBLINGS: u64 = 0x200;
const PAD: u64 = 0x2_0000;

/// A compression dictionary and an expansion dictionary.
struct Dictionary {
    compression: [u64; 512],
    expansion: [u64; 512],
}

/// Puts bytes at the left of a number.
///
/// - `bytes`: eight bytes or less.
fn left(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |number, &byte| number >> 8 | u64::from(byte) << 56)
}

impl Dictionary {
    /// Makes a dictionary with these symbols:
    ///
    /// - one symbol for each byte.
    /// - `a` and one of 17 letters. This needs one or two sibling descriptors.
    /// - `ab` with `cdef`, the additional characters of its only child.
    ///
    /// - `is_long`: true for long sibling descriptors.
    fn new(is_long: bool) -> Self {
        let mut compression = [0; 512];
        let mut expansion = std::array::from_fn(|index| 1 << 56 | (index as u64 & 0xFF) << 48);
        let letters = b"bcdefghijklmnopqr";
        let mut next = 256;
        let mut pair = |letter: u8| {
            expansion[next] = 2 << 56 | left(&[0, b'a', letter]);
            next += 1;
            next - 1
        };
        // The entry for `a`: six characters, which tell that there is a descriptor, the
        // examine-child bit of `ab`, the index of `ab`, and five letters.
        for &letter in &letters[..5] {
            pair(letter);
        }
        compression[usize::from(b'a')] = 6 << 61 | 1 << 60 | 256 << 40 | left(&letters[..5]) >> 24;
        // `ab` has one child, `abcdef`, with the additional characters `def`.
        compression[256] = 1 << 61 | 1 << 60 | 500 << 40 | left(b"c") >> 24;
        compression[500] = 3 << 53 | left(b"def") >> 24;
        let mut seconds = Vec::new();
        for group in letters[5..].chunks(if is_long { 14 } else { 7 }) {
            let index = pair(b' ');
            for &letter in group {
                pair(letter);
            }
            let count = group.len() as u64;
            if is_long {
                let first = group.len().min(6);
                compression[index] = count << 60 | left(&group[..first]) >> 16;
                seconds.push((index, left(&group[first..])));
            } else {
                // Zero tells that one more descriptor comes after this one.
                compression[index] = (count % 7) << 61 | left(group) >> 8;
            }
        }
        // The last characters, and their offset after the characters of `ab`.
        expansion[500] = 4 << 61 | 256 << 48 | left(b"cdef") >> 16 | 2;
        for (index, second) in seconds {
            expansion[index] = second;
        }
        // The descriptors do not have bits for the last children, which the CPU must
        // thus examine. An entry with zeros has no children, and agrees.
        Self { compression, expansion }
    }

    /// Writes the dictionary to main storage.
    ///
    /// - `machine`: the machine.
    fn write(&self, machine: &Machine<ZArch>) {
        let bytes: Vec<u8> =
            self.compression.iter().chain(&self.expansion).flat_map(|e| e.to_be_bytes()).collect();
        machine.write(DICTIONARY, &bytes);
    }
}

/// Runs `CMPSC`, and returns the condition code.
///
/// - `machine`: the machine, with a dictionary.
/// - `options`: the value of register 0 without the symbol size.
/// - `target`, `source`: the address and the length of the operands.
fn run(machine: &mut Machine<ZArch>, options: u64, target: (u64, u64), source: (u64, u64)) -> u8 {
    let dictionary = if options & EXPAND == 0 { DICTIONARY } else { DICTIONARY + 0x1000 };
    let registers = [SIZE_1 | options, dictionary, target.0, target.1, source.0, source.1];
    for (number, value) in (0..).zip(registers) {
        machine.cpu.set_register(Register::new(number), value);
    }
    machine.run("B263 0024");
    // The program ends with a program interruption.
    machine.read(ZArch::PROGRAM.old, 3)[2] >> 4 & 3
}

/// Returns the value of a register.
fn register(machine: &Machine<ZArch>, number: u8) -> u64 {
    machine.cpu.general_register(number.into())
}

/// Makes a machine that contains a dictionary and a text.
///
/// - `is_long`: true for long sibling descriptors.
/// - `text`: the text.
fn machine(is_long: bool, text: &[u8]) -> Machine<ZArch> {
    let machine = Machine::with_storage(&FeatureSet::default(), SIZE);
    Dictionary::new(is_long).write(&machine);
    machine.write(TEXT, text);
    machine
}

#[test]
fn expansion_is_the_opposite_of_compression() {
    let text = b"abcdefg, ab, abcd, ac ad af ag ah ai aj ak al am an ao ap aq ar as; a".repeat(300);
    let length = text.len() as u64;
    for options in [0, LONG_SIBLINGS] {
        let mut machine = machine(options != 0, &text);
        let condition = run(&mut machine, options, (SYMBOLS, 0x1_0000), (TEXT, length));
        assert_eq!(condition, 0);
        assert_eq!(register(&machine, 4), TEXT + length);
        assert_eq!(register(&machine, 5), 0);
        // The program knows the number of symbols from the address and the bit number.
        let (end, bit) = (register(&machine, 2), register(&machine, 1) & 7);
        let bits = (end - SYMBOLS) * 8 + bit;
        assert_eq!(bits % 9, 0);
        // Each copy of the text has 47 symbols.
        assert_eq!(bits / 9, 47 * 300, "options {options:X}");

        let symbols = (SYMBOLS, bits.div_ceil(8));
        let condition = run(&mut machine, EXPAND, (EXPANDED, length), symbols);
        assert_eq!(condition, 0);
        assert_eq!(register(&machine, 2), EXPANDED + length);
        assert!(machine.read(EXPANDED, text.len()) == text);
    }
}

#[test]
fn a_full_target_stops_the_instruction_between_symbols() {
    let mut machine = machine(false, b"abcdefabcdef");
    // The target has space for two symbols.
    assert_eq!(run(&mut machine, 0, (SYMBOLS, 3), (TEXT, 13)), 1);
    assert_eq!([2, 3, 4, 5].map(|n| register(&machine, n)), [SYMBOLS + 2, 1, TEXT + 12, 1]);
    assert_eq!(register(&machine, 1), DICTIONARY + 2);
    // Symbol 500 two times.
    assert_eq!(machine.read(SYMBOLS, 3), [0xFA, 0x7D, 0]);

    // The target has space for one symbol and a part of the second.
    assert_eq!(run(&mut machine, EXPAND, (EXPANDED, 11), (SYMBOLS, 3)), 1);
    assert_eq!(register(&machine, 3), 5);
    assert_eq!(machine.read(EXPANDED, 7), b"abcdef\0");
}

#[test]
fn zero_padding_goes_up_to_a_boundary() {
    let mut machine = machine(false, b"abcdef");
    machine.write(SYMBOLS, &[0xFF; 0x200]);
    assert_eq!(run(&mut machine, PAD, (SYMBOLS, 0x200), (TEXT, 6)), 0);
    // The next symbol starts in the second byte of the target.
    assert_eq!(machine.read(SYMBOLS, 3), [0xFA, 0, 0]);
    assert!(machine.read(0x4_1000, 0x100).iter().skip(1).all(|&byte| byte == 0));
    assert_eq!(machine.read(0x4_1100, 1), [0xFF]);
}

#[test]
fn an_incorrect_dictionary_causes_a_data_exception() {
    let mut machine = machine(false, b"xabc");
    // The entry for `a` has too many children.
    machine.write(DICTIONARY + 8 * u64::from(b'a'), &[0xFF; 8]);
    run(&mut machine, 0, (SYMBOLS, 100), (TEXT, 4));
    assert_eq!(machine.take_codes()[0], 7);
    // The registers tell that the first symbol is complete.
    assert_eq!(register(&machine, 4), TEXT + 1);
    assert_eq!(register(&machine, 1), DICTIONARY + 1);
}
