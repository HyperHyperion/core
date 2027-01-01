// SPDX-License-Identifier: QPL-1.0

//! Tests of the message-security assist. The crate `hh-crypto` tests the algorithms.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, FeatureSet, ZArch};
use hh_processor::Processor;
use support::{Machine, hex};

/// The size of main storage.
const SIZE: u64 = 0x8_0000;
/// The address of the parameter block.
const PARAMETERS: u64 = 0x8000;
/// The address of the message. It is not on a block boundary.
const MESSAGE: u64 = 0x2_0FF8;
/// The address of the result.
const RESULT: u64 = 0x4_0FF0;
/// The address of the counters.
const COUNTERS: u64 = 0x6_0FF8;
/// The bit of register 0 that selects the second operation of a function.
const MODIFIER: u64 = 0x80;
/// The key of the AES examples in NIST SP 800-38A, and the first block.
const KEY: &str = "2B7E1516 28AED2A6 ABF71588 09CF4F3C";
const CLEAR: &str = "6BC1BEE2 2E409F96 E93D7E11 7393172A";

/// Makes a machine with all features.
fn machine() -> Machine<ZArch> {
    Machine::with_storage(&FeatureSet::default(), SIZE)
}

/// Runs one instruction, and returns the condition code. Registers 2 and 3 give the result
/// and its length, 4 and 5 the message, and 6 the counters.
///
/// - `machine`: the machine.
/// - `instruction`: the hexadecimal digits of the instruction.
/// - `control`: the value of register 0.
/// - `length`: the length of the message.
fn run(machine: &mut Machine<ZArch>, instruction: &str, control: u64, length: u64) -> u8 {
    for (number, value) in
        (0..).zip([control, PARAMETERS, RESULT, length, MESSAGE, length, COUNTERS])
    {
        machine.cpu.set_register(Register::new(number), value);
    }
    machine.run(instruction);
    // The program ends with a program interruption.
    machine.read(ZArch::PROGRAM.old, 3)[2] >> 4 & 3
}

/// Returns the value of a register.
///
/// - `machine`: the machine.
/// - `number`: the number of the register.
fn register(machine: &Machine<ZArch>, number: usize) -> u64 {
    machine.cpu.general_register(number)
}

/// Returns the result of the query function.
///
/// - `features`: the features that are on.
/// - `instruction`: the hexadecimal digits of the instruction.
fn query<A: Arch>(features: &FeatureSet<A>, instruction: &str) -> u128 {
    let mut machine = Machine::<A>::with_features(features);
    machine.run(&format!("4100 0000 4110 0800 {instruction}"));
    u128::from_be_bytes(machine.read(0x800, 16).try_into().unwrap())
}

#[test]
fn each_extension_adds_functions() {
    let mut features = FeatureSet::<ZArch>::default();
    for (extension, names, expected) in [
        (
            5,
            "",
            [
                ("B92E0024", 0xF070_3838_0000_2828_0000_0000_0000_0000_u128),
                ("B92F0024", 0xF070_3838_0000_0000_1000_0000_0000_0000),
                ("B91E0024", 0xF070_3838_0000_0000_0000_0000_0000_0000),
                ("B93E0024", 0xF000_0000_0000_0000_4000_0000_0000_0000),
                ("B93C0024", 0x9000_0000_0000_0000_0000_0000_0000_A000),
            ],
        ),
        (
            3,
            "5 4",
            [
                ("B92E0024", 0xF070_3838_0000_0000_0000_0000_0000_0000),
                ("B92F0024", 0xF070_3838_0000_0000_1000_0000_0000_0000),
                ("B91E0024", 0xF070_0000_0000_0000_0000_0000_0000_0000),
                ("B93E0024", 0xF000_0000_0000_0000_0000_0000_0000_0000),
                ("B9280000", 0xF000_3800_0000_0000_0000_0000_0000_0000),
            ],
        ),
        (
            0,
            "3 2 1",
            [
                ("B92E0024", 0xF000_0000_0000_0000_0000_0000_0000_0000),
                ("B92F0024", 0xF000_0000_0000_0000_0000_0000_0000_0000),
                ("B91E0024", 0xF000_0000_0000_0000_0000_0000_0000_0000),
                ("B93E0024", 0xC000_0000_0000_0000_0000_0000_0000_0000),
                ("B93F0024", 0xC000_0000_0000_0000_0000_0000_0000_0000),
            ],
        ),
    ] {
        for name in names.split_whitespace() {
            features.set(&format!("message-security-assist-{name}"), false).unwrap();
        }
        for (instruction, functions) in expected {
            assert_eq!(query(&features, instruction), functions, "{instruction} {extension}");
        }
    }
    // A function that is off causes a specification exception.
    let mut machine = Machine::with_features(&features);
    machine.run("4100 0012 4110 0800 B92E 0024");
    assert_eq!(machine.take_codes()[0], 6);

    let functions = query(&FeatureSet::<Esa390>::default(), "B92E0024");
    assert_eq!(functions, 0xF000_3800_0000_0000_0000_0000_0000_0000);
}

#[test]
fn ciphers_continue_after_a_part_of_the_message() {
    let mut machine = machine();
    let message: Vec<u8> = (0..0x5000_u32).map(|index| (index * 13) as u8).collect();
    machine.write(MESSAGE, &message);
    machine.write_hex(PARAMETERS + 16, KEY);
    // KMC 2,4 enciphers 16 KB, and then the remaining bytes.
    assert_eq!(run(&mut machine, "B92F 0024", 18, 0x5000), 3);
    let remaining = register(&machine, 5);
    assert_eq!((register(&machine, 4), remaining), (MESSAGE + 0x4000, 0x1000));
    assert_eq!(register(&machine, 2), RESULT + 0x4000);
    machine.run("B92F 0024");
    assert_eq!(machine.read(ZArch::PROGRAM.old, 3)[2] >> 4 & 3, 0);
    assert_eq!((register(&machine, 4), register(&machine, 5)), (MESSAGE + 0x5000, 0));

    // The chaining value is the last block of the result.
    let secret = machine.read(RESULT, 0x5000);
    assert_eq!(machine.read(PARAMETERS, 16), secret[0x4FF0..]);
    // Decipher the result in its place: KMC 4,4.
    machine.write(MESSAGE, &secret);
    machine.write(PARAMETERS, &[0; 16]);
    assert_eq!(run(&mut machine, "B92F 0044", 18 | MODIFIER, 0x4000), 0);
    assert_eq!(machine.read(MESSAGE, 0x4000), message[..0x4000]);
}

#[test]
fn an_exception_keeps_the_completed_part() {
    let mut machine = machine();
    machine.write_hex(PARAMETERS, KEY);
    let length = 0x1000;
    for number in 0..2 {
        machine.cpu.set_register(Register::new(number), [18, PARAMETERS][usize::from(number)]);
    }
    machine.cpu.set_register(Register::new(2), RESULT);
    machine.cpu.set_register(Register::new(4), SIZE - 0x200);
    machine.cpu.set_register(Register::new(5), length);
    machine.run("B92E 0024");
    // The message goes past the end of storage: an addressing exception.
    assert_eq!(machine.take_codes()[0], 5);
    assert_eq!((register(&machine, 4), register(&machine, 5)), (SIZE, length - 0x200));
    assert_eq!(register(&machine, 2), RESULT + 0x200);
}

#[test]
fn counters_can_be_in_the_place_of_the_message() {
    let mut machine = machine();
    machine.write_hex(PARAMETERS, KEY);
    machine.write_hex(MESSAGE, CLEAR);
    machine.write_hex(COUNTERS, "F0F1F2F3 F4F5F6F7 F8F9FAFB FCFDFEFF");
    // KMCTR 4,4,6: the result replaces the message.
    assert_eq!(run(&mut machine, "B92D 6044", 18, 16), 0);
    assert_eq!(machine.read(MESSAGE, 16), hex("874D6191 B620E326 1BEF6864 990DB6CE"));
    let ends = [4, 5, 6].map(|number| register(&machine, number));
    assert_eq!(ends, [MESSAGE + 16, 0, COUNTERS + 16]);
}

#[test]
fn a_protected_key_operates_until_a_clear_reset() {
    for (function, clear_key, pattern) in [
        (18, KEY.to_owned(), 32),
        (19, format!("{KEY} 01020304 05060708"), 32),
        (20, format!("{KEY} {CLEAR}"), 32),
        (1, "13345779 9BBCDFF1".to_owned(), 24),
        (2, KEY.to_owned(), 24),
        (3, format!("{KEY} 01020304 05060708"), 24),
    ] {
        let mut machine = machine();
        let clear_key = hex(&clear_key);
        machine.write_hex(MESSAGE, CLEAR);
        machine.write(PARAMETERS, &clear_key);
        assert_eq!(run(&mut machine, "B92E 0024", function, 16), 0);
        let expected = machine.read(RESULT, 16);

        // PCKMO, and KM with the function for a protected key.
        run(&mut machine, "B928 0000", function, 0);
        let protected = machine.read(PARAMETERS, clear_key.len() + pattern);
        assert_ne!(protected[..clear_key.len()], clear_key);
        // The name of the partition is a part of the verification pattern.
        assert_eq!(protected[clear_key.len() + 8..][..3], hex("C8C5D9"));
        machine.write(RESULT, &[0; 16]);
        assert_eq!(run(&mut machine, "B92E 0024", function | 8, 16), 0);
        assert_eq!(machine.read(RESULT, 16), expected, "{function}");

        machine.cpu.system().renew_wrapping_keys();
        assert_eq!(run(&mut machine, "B92E 0024", function | 8, 16), 1);
        assert_eq!(register(&machine, 5), 16);
    }
}

#[test]
fn computations_complete_a_message() {
    let mut machine = machine();
    // The authentication code of an empty message in RFC 4493.
    machine.write_hex(PARAMETERS + 40, KEY);
    assert_eq!(run(&mut machine, "B92C 0000", 18, 0), 0);
    assert_eq!(machine.read(PARAMETERS + 24, 16), hex("BB1D6929 E9593728 7FA37D12 9B756746"));
    // The last block cannot have more than 128 bits.
    machine.write(PARAMETERS, &[129]);
    assert_eq!(run(&mut machine, "B92C 0000", 18, 0), 2);

    // The tweak of block 5 is the same after five blocks.
    machine.write_hex(PARAMETERS, KEY);
    machine.write(PARAMETERS + 16, &[0; 64]);
    machine.write(PARAMETERS + 16, &[0x33; 16]);
    assert_eq!(run(&mut machine, "B92C 0000", 50, 0), 0);
    let first = machine.read(PARAMETERS + 64, 16);
    machine.write(PARAMETERS + 47, &[5]);
    machine.write(PARAMETERS + 48, &[0; 32]);
    assert_eq!(run(&mut machine, "B92C 0000", 50, 0), 0);
    assert_eq!(machine.read(PARAMETERS + 48, 16), 128_u128.to_be_bytes());
    let fifth = machine.read(PARAMETERS + 64, 16);
    machine.write(PARAMETERS + 16, &first);
    assert_eq!(run(&mut machine, "B92E 0024", 50, 80), 0);
    assert_eq!(machine.read(PARAMETERS + 16, 16), fifth);
}

#[test]
fn the_generator_counts_its_requests() {
    let mut machine = machine();
    // The generator has no seed: a data exception.
    run(&mut machine, "B93C 0024", 3, 64);
    assert_eq!(machine.take_codes()[0], 7);
    // The seed is too long: a specification exception.
    run(&mut machine, "B93C 0024", 3 | MODIFIER, 513);
    assert_eq!(machine.take_codes()[0], 6);

    assert_eq!(run(&mut machine, "B93C 0024", 3 | MODIFIER, 512), 0);
    assert_eq!(machine.read(PARAMETERS, 16), hex("00000000 00000001 00000000 00000000"));
    let seeded = machine.read(PARAMETERS, 240);
    // A long request goes from right to left, and the CPU divides it.
    assert_eq!(run(&mut machine, "B93C 0024", 3, 0x3001), 0);
    assert_eq!(machine.read(PARAMETERS, 16), hex("00000000 00000002 00000000 00003001"));
    assert_eq!((register(&machine, 2), register(&machine, 3)), (RESULT, 0));
    let long = machine.read(RESULT, 0x3001);
    assert_ne!(long[0x3000], 0);
    // The same state gives the same numbers.
    machine.write(PARAMETERS, &seeded);
    assert_eq!(run(&mut machine, "B93C 0024", 3, 64), 0);
    assert_eq!(machine.read(RESULT, 64), long[..64]);
    assert_eq!(run(&mut machine, "B93C 0024", 3, 64), 0);
    assert_ne!(machine.read(RESULT, 64), long[..64]);
}

#[test]
fn incorrect_operands_cause_specification_exceptions() {
    for (instruction, control, length) in [
        ("B92E 0034", 18, 16),            // KM with an odd register.
        ("B92E 0004", 18, 16),            // KM with register 0.
        ("B92E 0024", 18, 8),             // A part of a block.
        ("B92E 0024", 21, 16),            // A function code that does not exist.
        ("B91E 0024", 18 | MODIFIER, 16), // KMAC has no modifier bit.
        ("B93E 0024", MODIFIER, 64),      // This is also true for the query function.
        ("B92A 0024", 18, 16),            // KMF with zero bytes of feedback.
        ("B92A 0024", 0x0900_0001, 9),    // KMF with more bytes than a DEA block.
        ("B92C 0000", 18 | MODIFIER, 0),  // PCC has no modifier bit.
    ] {
        let mut machine = machine();
        run(&mut machine, instruction, control, length);
        assert_eq!(machine.take_codes()[0], 6, "{instruction} {control:X}");
    }
}
