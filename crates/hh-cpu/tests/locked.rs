// SPDX-License-Identifier: QPL-1.0

//! Tests of locked operations and sort instructions that the data files from Hyperion
//! do not contain.

mod support;

use std::sync::Arc;
use std::thread;

use hh_cpu::format::Register;
use hh_cpu::{Cpu, Esa390, FeatureSet, ZArch};
use hh_processor::Processor;
use hh_storage::MainStorage;
use support::{Machine, hex, running_psw};

/// The address of the operands.
const DATA: u64 = 0x1000;

#[test]
fn locked_operations_change_two_operands_together() {
    const CPUS: u64 = 4;
    const COUNT: u64 = 2_000;
    let storage = Arc::new(MainStorage::new(0x1_0000).unwrap());
    // Each CPU adds one to the word at 1000, and stores the result also at 1100:
    // L 2,0(9); LR 3,2; AHI 3,1; LR 4,3; PLO 2,0(9),4,100(9); BRC 4,*-14; BRCT 8,*-22
    let program = "5820 9000 1832 A73A 0001 1843 EE24 9000 9100 A744 FFF9 A786 FFF5 0000";
    storage.write(0x200, &hex(program)).unwrap();
    storage.write(0x1A0, &running_psw::<ZArch>(0x200)).unwrap();
    storage.write(0x1D0, &support::wait_psw::<ZArch>(support::DONE)).unwrap();
    let instructions = Arc::new(FeatureSet::default().build().unwrap());
    thread::scope(|scope| {
        for _ in 0..CPUS {
            let mut cpu =
                Cpu::<ZArch>::new(Arc::clone(&storage), Arc::default(), Arc::clone(&instructions));
            scope.spawn(move || {
                // Register 0 selects compare-and-swap-and-store with 32-bit registers.
                for (register, value) in [(0, 12), (8, COUNT), (9, DATA)] {
                    cpu.set_register(Register::new(register), value);
                }
                cpu.restart();
                cpu.run(u64::MAX);
            });
        }
    });
    let word = |address| storage.load::<u32>(address).unwrap();
    assert_eq!(u64::from(word(DATA)), CPUS * COUNT);
    assert_eq!(word(DATA), word(DATA + 0x100));
}

#[test]
fn esa390_has_the_functions_with_32_bit_addresses_only() {
    let mut machine = Machine::<Esa390>::new();
    // LA 0,10E; PLO 2,1000(0),4,1100(0); IPM 5; the same with function 0D
    machine.cpu.set_register(Register::new(9), DATA);
    machine.run("4100 010E EE24 9000 9100 B222 0050 4100 010D EE24 9000 9100 B222 0060");
    assert_eq!(machine.cpu.general_register(5) >> 28, 3);
    assert_eq!(machine.cpu.general_register(6) >> 28, 0);

    // Function 0D: compare and swap and store, with a parameter list. The address of
    // the fourth operand is at offset 76.
    let mut machine = Machine::<Esa390>::new();
    machine.cpu.set_register(Register::new(9), DATA);
    machine.write_hex(DATA, "0000000000000007");
    machine.write_hex(DATA + 0x108, "0000000000000007");
    machine.write_hex(DATA + 0x118, "0000000000000008");
    machine.write_hex(DATA + 0x138, "0000000000000009");
    machine.write_hex(DATA + 0x148, "FFFFFFFF00001200");
    machine.run("4100 000D EE24 9000 9100");
    assert_eq!(machine.read(DATA, 8), hex("0000000000000008"));
    assert_eq!(machine.read(0x1200, 8), hex("0000000000000009"));
}

#[test]
fn sort_instructions_use_32_bit_codewords_in_31_bit_mode() {
    let mut machine = Machine::<Esa390>::new();
    machine.write(DATA, b"HYPERION");
    machine.write(DATA + 0x100, b"HYPERXXX");
    for (register, value) in [(1, DATA + 0x100), (2, 0), (3, DATA)] {
        machine.cpu.set_register(Register::new(register), value);
    }
    // CFC 6; IPM 7. The records are out of sequence.
    machine.run("B21A 0006 B222 0070");
    assert_eq!(machine.cpu.general_register(7) >> 28, 2);
    let codeword = !u32::from_be_bytes(*b"\0\0RX") & 0xFFFF | 6 << 16;
    assert_eq!(machine.cpu.general_register(2), codeword.into());
    assert_eq!(machine.cpu.general_register(1), DATA);
    assert_eq!(machine.cpu.general_register(3), DATA + 0x100);

    // UPT: the nodes at offsets 20 and 10 have a lower and a higher codeword.
    let mut machine = Machine::<Esa390>::new();
    machine.write_hex(DATA + 0x20, "00000004 AAAAAAAA");
    machine.write_hex(DATA + 0x10, "00000009 BBBBBBBB");
    machine.write_hex(DATA + 0x08, "00000009 CCCCCCCC");
    for (register, value) in [(0, 5), (1, 0xDDDD_DDDD), (4, DATA), (5, 0x40)] {
        machine.cpu.set_register(Register::new(register), value);
    }
    machine.run("0102");
    assert_eq!(machine.read(DATA + 0x10, 8), hex("00000005DDDDDDDD"));
    let registers = [0, 1, 2, 3, 5].map(|number| machine.cpu.general_register(number));
    assert_eq!(registers, [9, 0xBBBB_BBBB, 9, 0xCCCC_CCCC, 8]);
}
