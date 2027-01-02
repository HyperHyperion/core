// SPDX-License-Identifier: QPL-1.0

//! A CPU saves the result of the storage checks for the next access. These tests do an access
//! that is permitted, cause an event that makes the result incorrect, and then do the same
//! access again.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Cr0, Esa390, S370, Space};
use hh_storage::{KeyBlock, StorageKey};
use support::tables::{machine as machine_with_tables, run as run_in_space};
use support::{Machine, START};

/// The operand of the programs.
const DATA: u64 = 0x4000;
/// The program interruption code of a protection exception.
const PROTECTION: u16 = 4;
/// The code of the exception after the end of each program.
const END: u16 = 1;

/// Makes a machine. Register 9 contains the address of the operand, and register 2 a storage
/// key. The blocks at address 0 and of the operand have the key 1.
///
/// - `key`: the contents of register 2.
fn machine<A: Arch>(key: u64) -> Machine<A> {
    let mut machine = Machine::<A>::new();
    machine.cpu.set_register(Register::new(2), key);
    machine.cpu.set_register(Register::new(9), DATA);
    for block in [0, DATA] {
        machine.storage.keys().set(block, KeyBlock::FourK, StorageKey::new(0x10));
    }
    machine
}

/// Runs a program with an access key, and returns the program interruption codes.
///
/// - `machine`: the machine.
/// - `key`: the access key, in the high four bits.
/// - `program`: the instructions, as hexadecimal digits.
fn run<A: Arch>(machine: &mut Machine<A>, key: u8, program: &str) -> Vec<u16> {
    machine.run_with(program, |psw| psw[1] |= key);
    machine.take_codes()
}

#[test]
fn a_new_storage_key_applies_to_the_next_access() {
    // ST 1,0(9); SSKE 2,9; ST 1,4(9)
    assert_eq!(
        run(&mut machine::<Esa390>(0x20), 0x10, "5010 9000 B22B 0029 5010 9004"),
        [PROTECTION]
    );
    // L 1,0(9); SSKE 2,9; L 1,4(9). Without fetch protection, the access is permitted.
    let program = "5810 9000 B22B 0029 5810 9004";
    assert_eq!(run(&mut machine::<Esa390>(0x28), 0x10, program), [PROTECTION]);
    assert_eq!(run(&mut machine::<Esa390>(0x20), 0x10, program), [END]);
}

#[test]
fn another_cpu_can_change_a_storage_key() {
    let mut machine = machine::<Esa390>(0);
    let at = Space::from(Register::new(9)).at(DATA);
    let key = || machine.storage.keys().get(DATA, KeyBlock::FourK).bits();
    let record = StorageKey::REFERENCE | StorageKey::CHANGE;
    machine.cpu.store(at, 1u32).unwrap();
    assert_eq!(key(), 0x10 | record);
    machine.storage.keys().set(DATA, KeyBlock::FourK, StorageKey::new(0x30));
    machine.cpu.store(at, 2u32).unwrap();
    assert_eq!(key(), 0x30 | record);
}

#[test]
fn the_cpu_records_an_access_again_after_a_reset() {
    let mut machine = machine::<Esa390>(0x10);
    // ST 1,0(9); SSKE 2,9; ISKE 3,9; L 1,0(9); ISKE 4,9; ST 1,0(9); ISKE 5,9; RRBE 0,9;
    // ISKE 6,9; L 1,0(9); ISKE 7,9
    let program = "5010 9000 B22B 0029 B229 0039 5810 9000 B229 0049 5010 9000 B229 0059 \
                   B22A 0009 B229 0069 5810 9000 B229 0079";
    assert_eq!(run(&mut machine, 0, program), [END]);
    let keys = [3, 4, 5, 6, 7].map(|register| machine.gr(register) & 0xFF);
    assert_eq!(keys, [0x10, 0x14, 0x16, 0x12, 0x16]);
}

#[test]
fn a_new_access_key_applies_to_the_next_access() {
    // ST 1,0(9); SPKA 20; ST 1,0(9)
    let program = "5010 9000 B20A 0020 5010 9000";
    assert_eq!(run(&mut machine::<Esa390>(0), 0x10, program), [PROTECTION]);
}

#[test]
fn a_new_prefix_moves_the_low_addresses() {
    let mut machine = machine::<Esa390>(0);
    // L 1,800; SPX 804; L 2,800
    let program = "5810 0800 B210 0804 5820 0800";
    machine.write_hex(0x800, "0000 0001 0000 4000");
    machine.write_hex(DATA + 0x800, "0000 0002");
    // The program continues in the new prefix area, and ends with its new PSW.
    machine.write_hex(DATA + START, program);
    let psw = machine.read(Esa390::PROGRAM.new, 8);
    machine.write(DATA + Esa390::PROGRAM.new, &psw);
    assert_eq!(run(&mut machine, 0, program), [END]);
    assert_eq!((machine.gr(1), machine.gr(2)), (1, 2));
}

#[test]
fn protection_can_apply_to_a_part_of_a_block() {
    let control = Register::new(0);
    // Low-address protection: ST 1,800; ST 1,1FC
    let mut low = machine::<Esa390>(0);
    low.cpu.set_control_register(control, Cr0::LOW_ADDRESS as u32);
    assert_eq!(run(&mut low, 0, "5010 0800 5010 01FC"), [PROTECTION]);

    // The control bit can change: ST 1,1FC; LCTL 0,0,810; ST 1,1FC
    let mut low = machine::<Esa390>(0);
    low.write(0x810, &(Cr0::LOW_ADDRESS as u32).to_be_bytes());
    assert_eq!(run(&mut low, 0, "5010 01FC B700 0810 5010 01FC"), [PROTECTION]);

    // The fetch-protection override: L 1,7FC; L 1,800. The program is also in the block.
    let mut fetch = machine::<Esa390>(0);
    fetch.storage.keys().set(0, KeyBlock::FourK, StorageKey::new(0x18));
    fetch.cpu.set_control_register(control, Cr0::FETCH_OVERRIDE as u32);
    assert_eq!(run(&mut fetch, 0x20, "5810 07FC 5810 0800"), [PROTECTION]);
    assert_eq!(run(&mut fetch, 0x20, "5810 07FC 5810 07F8"), [END]);
}

#[test]
fn s370_has_a_key_for_each_two_k() {
    let mut machine = machine::<S370>(0);
    machine.storage.keys().set(DATA + 0x800, KeyBlock::TwoK, StorageKey::new(0x20));
    // ST 1,0(9); ST 1,7FC(9)
    assert_eq!(run(&mut machine, 0x10, "5010 9000 5010 97FC"), [END]);
    // ST 1,0(9); ST 1,800(9)
    assert_eq!(run(&mut machine, 0x10, "5010 9000 5010 9800"), [PROTECTION]);
}

#[test]
fn a_program_can_change_its_next_instruction() {
    let mut machine = machine::<Esa390>(0);
    // MVI 207,5; LA 3,1
    assert_eq!(run(&mut machine, 0, "9205 0207 4130 0001"), [END]);
    assert_eq!(machine.gr(3), 5);
}

#[test]
fn a_control_register_selects_different_tables() {
    let mut machine = machine_with_tables::<Esa390>();
    // L 1,0(9); STCTL 7,7,800; LCTL 1,1,800; L 2,0(9)
    let program = "5810 9000 B677 0800 B711 0800 5820 9000";
    assert_eq!(run_in_space(&mut machine, 0, program), []);
    assert_eq!((machine.gr(1), machine.gr(2)), (0xC000, 0xD000));
}
