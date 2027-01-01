// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions that steer the clock, and of `ECTG` and `SCKPF`.

mod support;

use hh_cpu::ZArch;
use hh_cpu::format::Register;
use hh_processor::{Clock, Processor};
use support::{Machine, hex, running_psw};

/// The address of the parameter block.
const BLOCK: u64 = 0x800;
/// The operation exception at the end of each program.
const END: u16 = 1;
/// The number of TOD units in one second.
const SECOND: u64 = 4_096_000_000;

/// Does one function of `PTFF`, and returns the program interruption code.
///
/// - `machine`: the machine.
/// - `function`: the contents of register 0.
/// - `block`: the parameter block, or an empty slice for a query.
fn steer(machine: &mut Machine<ZArch>, function: u64, block: &[u8]) -> u16 {
    machine.write(BLOCK, block);
    machine.cpu.set_register(Register::new(0), function);
    machine.cpu.set_register(Register::new(1), BLOCK);
    // PTFF
    machine.run("0104");
    machine.take_codes()[0]
}

/// Reads a doubleword of the parameter block.
///
/// - `machine`: the machine.
/// - `index`: the number of the doubleword.
fn doubleword(machine: &Machine<ZArch>, index: u64) -> u64 {
    let bytes = machine.read(BLOCK + 8 * index, 8);
    u64::from_be_bytes(bytes.try_into().expect("the length is eight"))
}

#[test]
fn the_first_function_shows_the_available_functions() {
    let mut machine = Machine::<ZArch>::new();
    assert_eq!(steer(&mut machine, 0, &[]), END);
    assert_eq!(machine.read(BLOCK, 16), hex("FC00 0000 0000 0000 F400 0000 0000 0000"));
    // A function that does not exist, and a code with the high bit on.
    for function in [6, 68, 0x80, 0xC1] {
        assert_eq!(steer(&mut machine, function, &[]), 6, "{function}");
    }
}

#[test]
fn a_program_changes_the_offsets_of_the_clock() {
    let mut machine = Machine::<ZArch>::new();
    // The epoch difference is one second. Then the steering offset becomes -2 seconds.
    assert_eq!(steer(&mut machine, 65, &SECOND.to_be_bytes()), END);
    assert_eq!(steer(&mut machine, 64, &(SECOND * 2).wrapping_neg().to_be_bytes()), END);
    let before = machine.cpu.clock().physical();
    assert_eq!(steer(&mut machine, 5, &[0xFF; 40]), END);
    let physical = doubleword(&machine, 0);
    assert!((before..=machine.cpu.clock().physical()).contains(&physical));
    let offsets = [1, 2, 3, 4].map(|index| doubleword(&machine, index) as i64);
    let second = SECOND as i64;
    assert_eq!(offsets, [-2 * second, -second, second, 0]);
    assert!(machine.cpu.clock().now() < machine.cpu.clock().physical());

    // The clock has no data about UTC.
    assert_eq!(steer(&mut machine, 4, &[0xFF; 257]), END);
    assert_eq!(machine.read(BLOCK, 257), [&[0; 256][..], &[0xFF]].concat());
}

#[test]
fn each_change_of_a_rate_starts_an_episode() {
    let mut machine = Machine::<ZArch>::new();
    assert_eq!(steer(&mut machine, 66, &hex("0000 1000")), END);
    assert_eq!(steer(&mut machine, 67, &hex("FFFF FF00")), END);
    assert_eq!(steer(&mut machine, 2, &[]), END);
    let [physical, old, new] = [0, 1, 4].map(|index| doubleword(&machine, index));
    assert!(old < new && new < physical);
    assert_eq!(machine.read(BLOCK + 24, 8), hex("0000 1000 0000 0000"));
    assert_eq!(machine.read(BLOCK + 48, 8), hex("0000 1000 FFFF FF00"));
}

#[test]
fn only_a_control_program_changes_the_clock() {
    let mut machine = Machine::<ZArch>::new();
    for (function, code) in [(3u64, END), (65, 2), (68, 6)] {
        machine.cpu.set_register(Register::new(0), function);
        machine.cpu.set_register(Register::new(1), BLOCK);
        machine.run_with("0104", |psw| psw[1] |= 1);
        assert_eq!(machine.take_codes(), [code], "{function}");
    }
}

#[test]
fn the_cpu_time_uses_three_operands() {
    let mut machine = Machine::<ZArch>::new();
    machine.write(0x300, &SECOND.to_be_bytes());
    machine.write_hex(0x308, "1111 1111 1111 1111 2222 2222 2222 2222");
    // SPT 0x300; LA 5,0x310; ECTG 0x300,0x308,5
    machine.run("B208 0300 4150 0310 C851 0300 0308");
    assert_eq!(machine.take_codes(), [END]);
    let [time, second, third] = [0, 1, 5].map(|number| machine.cpu.general_register(number));
    assert!(time > 0 && Clock::duration(time).as_secs() < 1);
    assert_eq!((second, third), (0x1111_1111_1111_1111, 0x2222_2222_2222_2222));
}

#[test]
fn the_extended_clock_contains_the_programmable_field() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0000 ABCD 0001 0000");
    // L 0,0x300; SCKPF; STCKE 0x800; L 0,0x304; SCKPF
    machine.run("5800 0300 0107 B278 0800 5800 0304 0107");
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x80E, 2), hex("ABCD"));
    machine.cpu.initial_reset();
    machine.write(0x1A0, &running_psw::<ZArch>(0x200));
    machine.run("B278 0800");
    assert_eq!(machine.read(0x80E, 2), [0; 2]);
}
