// SPDX-License-Identifier: QPL-1.0

//! Tests of interruptions, protection and prefixing.

mod support;

use hh_cpu::{Esa390, S370, ZArch};
use hh_processor::{Exit, Processor};
use hh_storage::{KeyBlock, StorageKey};
use support::{Machine, hex, running_psw};

const WAIT: Exit = Exit::Wait { interruptible: false };

#[test]
fn program_interruption_stores_length_and_code() {
    let mut machine = Machine::<ZArch>::new();
    // The operand of LPSWE must be on a doubleword boundary.
    assert_eq!(machine.run("B2B2 0001"), WAIT);
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x8C, 4), hex("0004 0006"));
    assert_eq!(machine.read(0x150, 16), hex("0000 0001 8000 0000 0000 0000 0000 0204"));
}

#[test]
fn supervisor_call_from_the_problem_state() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x1C0, "0002 0001 8000 0000 0000 0000 0000 0123");
    machine.write_hex(0x300, "0001 0001 8000 0000 0000 0000 0000 0400");
    machine.write_hex(0x400, "0A07");
    assert_eq!(machine.run("B2B2 0300"), WAIT);
    assert_eq!(machine.read(0x88, 4), hex("0002 0007"));
    assert_eq!(machine.read(0x140, 16), hex("0001 0001 8000 0000 0000 0000 0000 0402"));
    assert_eq!(machine.cpu.psw()[15], 0x23);
    // The same program in the problem state cannot load a PSW.
    machine.write_hex(0x400, "B2B2 0300");
    machine.run("B2B2 0300");
    assert_eq!(machine.take_codes(), [2]);
}

#[test]
fn invalid_program_new_psw_stops_the_cpu() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x1D0, "0000 0001 0000 0000 FFFF FFFF DEAD DEAD");
    assert_eq!(machine.run("0000"), Exit::ProgramLoop);
    assert_eq!(machine.take_codes(), [1]);
    // The CPU stays stopped until a restart.
    assert_eq!(machine.cpu.run(10), Exit::ProgramLoop);
}

#[test]
fn program_new_psw_that_fails_again_stops_the_cpu() {
    let mut machine = Machine::<Esa390>::new();
    machine.write(0x68, &running_psw::<Esa390>(0x200));
    assert_eq!(machine.run("0000"), Exit::ProgramLoop);
}

#[test]
fn invalid_restart_psw_stores_length_zero() {
    let mut machine = Machine::<ZArch>::new();
    machine.run("0000");
    machine.take_codes();
    machine.write_hex(0x1A0, "0000 0001 0000 0000 0000 0000 0000 0200");
    machine.cpu.restart();
    assert_eq!(machine.cpu.run(1), WAIT);
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x8C, 4), hex("0000 0006"));
    assert_eq!(machine.read(0x150, 16), machine.read(0x1A0, 16));
}

#[test]
fn basic_control_old_psw_contains_length_and_code() {
    let mut machine = Machine::<S370>::new();
    machine.write_hex(0x300, "0000 0000 0000 0400");
    // CLI with an operand outside storage, in BC mode: length code 2.
    machine.write_hex(0x400, "58C0 0410 9500 C000 0000 0000 0000 0000 00FF FFFF");
    machine.run("8200 0300");
    assert_eq!(machine.take_codes(), [5]);
    assert_eq!(machine.read(0x28, 8), hex("0000 0005 8000 0408"));
    // BC mode does not store the code in the prefix area.
    assert_eq!(machine.read(0x8C, 4), [0; 4]);
}

#[test]
fn translation_is_not_silent() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0400 0001 8000 0000 0000 0000 0000 0400");
    assert!(matches!(machine.run("B2B2 0300"), Exit::Unsupported(_)));
}

#[test]
fn prefixing_exchanges_two_areas() {
    let mut machine = Machine::<ZArch>::new();
    machine.write(0x4000, &machine.read(0, 0x200));
    machine.write_hex(0x41A0, "0000 0001 8000 0000 0000 0000 0000 6000");
    machine.cpu.set_prefix(0x4000);
    // L 1,0x300; LAY 3,0x4000; L 2,0x300(3); then an operation exception.
    machine.write_hex(0x4300, "1111 1111");
    machine.write_hex(0x0300, "2222 2222");
    machine.write_hex(0x6000, "5810 0300 E330 0000 0471 5820 3300 0000");
    machine.cpu.restart();
    assert_eq!(machine.cpu.run(100), WAIT);
    assert_eq!((machine.gr(1), machine.gr(2)), (0x1111_1111, 0x2222_2222));
    assert_eq!(machine.read(0x4150 + 14, 2), hex("6010"));
    assert_eq!(machine.read(0x150, 16), [0; 16]);
}

#[test]
fn storage_keys_protect_storage() {
    let mut machine = Machine::<ZArch>::new();
    let keys = |key| machine.storage.keys().set(0x2000, KeyBlock::FourK, StorageKey::new(key));
    // The program gets key 1 and accesses a block with key 2.
    machine.write_hex(0x300, "0010 0001 8000 0000 0000 0000 0000 0400");
    machine.write_hex(0x310, "0000 0000 0000 2004");
    keys(0x20);
    // LG 1,0x310; L 2,0(1) is permitted; ST 2,0(1) is not.
    machine.write_hex(0x400, "E310 0310 0004 5820 1000 5020 1000");
    machine.run("B2B2 0300");
    assert_eq!(machine.take_codes(), [4]);
    assert_eq!(machine.read(0x150 + 8, 8), hex("0000 0000 0000 040E"));
    assert_eq!(machine.read(0xA8, 8), hex("0000 0000 0000 2000"));
    // With fetch protection, the fetch is not permitted.
    let keys = |key| machine.storage.keys().set(0x2000, KeyBlock::FourK, StorageKey::new(key));
    keys(0x28);
    machine.run("B2B2 0300");
    assert_eq!(machine.take_codes(), [4]);
    assert_eq!(machine.read(0x150 + 8, 8), hex("0000 0000 0000 040A"));
}
