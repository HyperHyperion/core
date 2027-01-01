// SPDX-License-Identifier: QPL-1.0

//! Tests of the transactional-execution facilities.

mod support;

use std::sync::Arc;
use std::thread;

use hh_cpu::format::Register;
use hh_cpu::{Cpu, FeatureSet, ZArch};
use hh_processor::{Exit, Processor};
use hh_storage::MainStorage;
use support::{Machine, START, hex, running_psw};

/// The bit of control register 0 that permits transactions.
const TRANSACTIONS: u64 = 1 << 55;
/// The bit of control register 0 that prevents the filter.
const FILTER_OVERRIDE: u64 = 1 << 54;
/// The place of the diagnostic block in the tests.
const BLOCK: u64 = 0x800;
/// `LGHI 8,0x800`, and `TBEGIN 0(8),I2`, without I2.
const BEGIN: &str = "A7890800 E5608000";
/// `BRC 7,0x300` after `BEGIN`: continues at 0x300 after an abort.
const ON_ABORT: &str = "A774007B";

/// Makes a machine that permits transactions. The program at 0x300 puts the condition code
/// into register 15 and ends.
fn machine() -> Machine<ZArch> {
    let mut machine = Machine::new();
    machine.cpu.set_control_register(Register::new(0), TRANSACTIONS);
    // IPM 15, and an operation exception
    machine.write_hex(0x300, "B22200F0 0000");
    machine
}

/// Runs the start of a transaction and then more instructions.
///
/// - `machine`: the machine.
/// - `controls`: the second operand of `TBEGIN`, as hexadecimal digits.
/// - `program`: the other instructions, as hexadecimal digits.
/// - returns: the condition code after the abort, or `None` if the transaction did not abort.
fn run(machine: &mut Machine<ZArch>, controls: &str, program: &str) -> Option<u32> {
    machine.cpu.set_general_register(15, 0xF000_0000);
    machine.run(&format!("{BEGIN} {controls} {ON_ABORT} {program}"));
    let condition = machine.gr(15) >> 28;
    (condition != 15).then_some(condition)
}

/// Returns a field of the diagnostic block.
///
/// - `machine`: the machine.
/// - `offset`: the offset of the field.
/// - `length`: the number of bytes.
fn field(machine: &Machine<ZArch>, offset: u64, length: usize) -> u64 {
    machine.read(BLOCK + offset, length).iter().fold(0, |value, &byte| value << 8 | u64::from(byte))
}

/// Returns the abort code in the diagnostic block.
fn abort_code(machine: &Machine<ZArch>) -> u64 {
    field(machine, 8, 8)
}

#[test]
fn a_complete_transaction_keeps_its_changes() {
    let mut machine = machine();
    machine.write_hex(0x700, "00000005");
    // L 1,0x700; AHI 1,1; ST 1,0x700; L 2,0x700; TBEGIN 0,0; ETND 3; TEND; ETND 4; TEND;
    // ETND 5; IPM 6; TEND; IPM 7
    let program = "58100700 A71A0001 50100700 58200700 E56000000000 B2EC0030 B2F80000
        B2EC0040 B2F80000 B2EC0050 B2220060 B2F80000 B2220070";
    assert_eq!(run(&mut machine, "0000", program), None);
    assert_eq!((1..6).map(|n| machine.gr(n)).collect::<Vec<_>>(), [6, 6, 2, 1, 0]);
    assert_eq!([6, 7].map(|n| machine.gr(n) >> 28), [0, 2]);
    assert_eq!(machine.read(0x700, 4), [0, 0, 0, 6]);
    assert_eq!(field(&machine, 0, 1), 0);
}

#[test]
fn an_abort_restores_registers_and_storage() {
    let mut machine = machine();
    for register in 0..8 {
        machine.cpu.set_general_register(register, 0x1_0000_0000 + register as u64);
    }
    // LGHI 2,-1; LGHI 4,-1; ST 2,0x700; NTSTG 4,0x780; TABORT 0x123
    let program = "A729FFFF A749FFFF 50200700 E34007800025 B2FC0123";
    // The abort restores registers 2 and 3.
    assert_eq!(run(&mut machine, "4000", program), Some(3));
    assert_eq!(machine.cpu.general_register(2), 0x1_0000_0002);
    assert_eq!(machine.cpu.general_register(4), u64::MAX);
    assert_eq!(machine.read(0x700, 4), [0; 4]);
    assert_eq!(machine.read(0x780, 8), [0xFF; 8]);
    assert_eq!((field(&machine, 0, 2), field(&machine, 6, 2)), (0x0100, 1));
    assert_eq!(abort_code(&machine), 0x123);
    // The address of TABORT, and register 2 before the abort.
    assert_eq!(field(&machine, 24, 8), START + 14 + 18);
    assert_eq!(field(&machine, 128 + 16, 8), u64::MAX);
    assert_eq!(run(&mut machine, "4000", "B2FC0100"), Some(2));
}

#[test]
fn restricted_instructions_abort() {
    let mut machine = machine();
    // The controls, and the instruction.
    for (controls, instruction) in [
        // STCTG 0,0,0x700; SVC 1; STFLE 0x700
        ("000C", "EB0007000025"),
        ("000C", "0A01"),
        ("000C", "B2B00700"),
        // LZDR 0 without F; SAR 1,1 without A; EX 0,0x340, which executes SAR
        ("0008", "B3750000"),
        ("0004", "B24E0011"),
        ("0004", "44000340"),
        // TBEGIN 0,0x0008; LZDR 0. The inner level does not permit it.
        ("000C", "E56000000008 B3750000"),
    ] {
        machine.write_hex(0x340, "B24E0011");
        assert_eq!(run(&mut machine, controls, instruction), Some(3), "{instruction}");
        assert_eq!(abort_code(&machine), 11, "{instruction}");
        // Only the operation exception at the end.
        assert_eq!(machine.take_codes(), [1]);
    }
    // SAR 1,1; TEND; and after the inner level, the outer level permits the instruction.
    assert_eq!(run(&mut machine, "0008", "B24E0011 B2F80000"), None);
    let program = "E56000000000 B2F80000 B24E0011 B2F80000";
    assert_eq!(run(&mut machine, "0008", program), None);
}

#[test]
fn the_filter_prevents_interruptions() {
    let mut machine = machine();
    // SR 1,1; DR 0,1: the class of a divide exception is 3.
    let divide = "1B11 1D01";
    assert_eq!(run(&mut machine, "0001", divide), Some(3));
    assert_eq!((abort_code(&machine), field(&machine, 36, 4)), (12, 0x0002_0209));
    assert_eq!(machine.take_codes(), [1]);
    // LGHI 1,-1; L 2,0(1): the class of an addressing exception is 2.
    let access = "A719FFFF 58201000";
    assert_eq!(run(&mut machine, "0002", access), Some(3));
    assert_eq!(machine.take_codes(), [1]);

    // An interruption occurs if the filter is for a different class, or if the control
    // program prevents the filter. The old PSW points to the instruction after TBEGIN.
    for (override_filter, controls, program, code) in [
        (0, "0000", divide, 0x209),
        (0, "0001", access, 0x205),
        (FILTER_OVERRIDE, "0002", divide, 0x209),
    ] {
        let control = TRANSACTIONS | override_filter;
        machine.cpu.set_control_register(Register::new(0), control);
        assert_eq!(run(&mut machine, controls, program), None);
        assert_eq!(machine.take_codes(), [code]);
        assert_eq!(machine.read(0x158, 8), (START + 10).to_be_bytes());
        // Condition code 2 in the old PSW.
        assert_eq!(machine.read(0x152, 1)[0] >> 4 & 3, 2);
        assert_eq!(machine.read(0x1808, 8), 4u64.to_be_bytes());
        assert_eq!(abort_code(&machine), 4);
    }
    // An operation exception always causes an interruption.
    machine.cpu.set_control_register(Register::new(0), TRANSACTIONS);
    assert_eq!(run(&mut machine, "0002", "0000"), None);
    assert_eq!(machine.take_codes(), [0x201]);
}

#[test]
fn a_constrained_transaction_has_strict_rules() {
    let mut machine = machine();
    // TBEGINC 0,0xFF00; LGHI 1,5; TEND
    machine.run("E5610000FF00 A7190005 B2F80000");
    assert_eq!((machine.gr(1), machine.take_codes()), (5, vec![1]));
    // 32 instructions and TEND
    let program = |count| format!("E5610000FF00 {} B2F80000", "A71A0001".repeat(count));
    machine.run(&program(32));
    assert_eq!((machine.gr(1), machine.take_codes()), (37, vec![1]));
    for program in [
        program(33),
        // MVC 0x700(1),0x701; BRC 15,*-4; LD 0,0x700; TBEGINC 0,0; TABORT 0x100
        "E5610000FF00 D20007000701".into(),
        "E5610000FF00 A7F4FFFE".into(),
        "E5610000FF00 68000700".into(),
        "E5610000FF00 E56100000000".into(),
        "E5610000FF00 B2FC0100".into(),
        // BRC 15,*+256, and then TEND
        format!("E5610000FF00 A7F40080 {} B2F80000", "00".repeat(252)),
    ] {
        machine.run(&program);
        assert_eq!(machine.take_codes(), [0x218], "{program}");
        // The old PSW points to TBEGINC.
        assert_eq!(machine.read(0x158, 8), START.to_be_bytes());
        // The transaction was constrained.
        assert_eq!(machine.read(0x1800, 2), [1, 0x40]);
        assert_eq!(machine.gr(1), 37);
    }
    // A constrained transaction in a different transaction has only the usual rules.
    assert_eq!(run(&mut machine, "0000", "E56100000000 D20007000701 B2F80000 B2F80000"), None);
}

#[test]
fn the_instructions_examine_the_state() {
    let mut machine = machine();
    for (program, code) in [
        // TABORT 0x100 with no transaction; TABORT 255; TBEGIN 0,3; TBEGINC 0(1),0;
        // NTSTG 1,0x704; EX 0,0x340, which executes TEND
        ("B2FC0100", 0x13),
        ("B2FC00FF", 6),
        ("E56000000003", 6),
        ("E56110000000", 6),
        ("E31007040025", 6),
        ("44000340", 3),
    ] {
        machine.write_hex(0x340, "B2F80000");
        machine.run(program);
        assert_eq!(machine.take_codes(), [code], "{program}");
    }
    machine.cpu.set_control_register(Register::new(0), 0u64);
    // TBEGIN 0,0; TBEGINC 0,0; TEND; ETND 1
    for program in ["E56000000000", "E56100000000", "B2F80000", "B2EC0010"] {
        machine.run(program);
        assert_eq!(machine.take_codes(), [0x13], "{program}");
    }
}

#[test]
fn the_nesting_depth_has_a_limit() {
    let mut machine = machine();
    let inner = "E56000000000";
    assert_eq!(run(&mut machine, "0000", &format!("{} B2EC0010", inner.repeat(14))), None);
    assert_eq!(machine.gr(1), 15);
    assert_eq!(run(&mut machine, "0000", &inner.repeat(15)), Some(3));
    assert_eq!((abort_code(&machine), field(&machine, 6, 2)), (13, 15));
}

#[test]
fn a_transaction_sees_its_own_changes() {
    let mut machine = machine();
    machine.write(0x6F0, &[0xAB; 32]);
    // MVC 0x700(16),0x6F0; MVC 0x0F8(16,2),0x700, across two lines; TEND. Register 2 contains
    // 0x1000.
    machine.cpu.set_general_register(2, 0x1000);
    let program = "D20F070006F0 D20F20F80700 B2F80000";
    assert_eq!(run(&mut machine, "0000", program), None);
    assert_eq!(machine.read(0x10F8, 16), [0xAB; 16]);

    // MVC 0x214(2),0x340 changes the next instruction from LR 1,2 into LR 1,3.
    machine.write_hex(0x340, "1813");
    machine.cpu.set_general_register(3, 0x33);
    assert_eq!(run(&mut machine, "0000", "D20102140340 1812 B2F80000"), None);
    assert_eq!(machine.gr(1), 0x33);
}

#[test]
fn a_transaction_with_too_many_pages_aborts() {
    let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), 0x20_0000);
    machine.cpu.set_control_register(Register::new(0), TRANSACTIONS);
    machine.write_hex(0x300, "B22200F0 0000");
    // LGHI 1,300; LLILH 2,1; loop: STG 2,0(2); AGHI 2,0x1000; BRCTG 1,loop; TEND
    let program = "A719012C A52E0001 E32020000024 A72B1000 A717FFFB B2F80000";
    assert_eq!(run(&mut machine, "0000", program), Some(2));
    assert_eq!(abort_code(&machine), 8);
    assert_eq!(machine.read(0x1_0000, 8), [0; 8]);
}

#[test]
fn control_register_2_causes_random_aborts() {
    let mut machine = machine();
    machine.cpu.set_control_register(Register::new(2), 1u64);
    assert!(run(&mut machine, "0000", "B2F80000").is_some());
    assert_eq!(abort_code(&machine), 255);
    // The same for the problem state only.
    machine.cpu.set_control_register(Register::new(2), 5u64);
    assert_eq!(run(&mut machine, "0000", "B2F80000"), None);
}

#[test]
fn an_order_aborts_the_transaction() {
    let mut machine = machine();
    // ST 1,0x700; BRC 15,*
    machine.cpu.set_general_register(1, 7);
    run(&mut machine, "0000", "50100700 A7F40000");
    machine.cpu.restart();
    assert_eq!(machine.read(0x700, 4), [0; 4]);
    assert_eq!(abort_code(&machine), 255);
}

/// Each CPU adds one to two counters in a transaction, and examines that they are equal. Some
/// of them use a constrained transaction. Thus the counters have the correct sum at the end.
#[test]
fn transactions_of_many_cpus_are_separate() {
    const CPUS: usize = 4;
    const COUNT: u32 = 3000;
    // LGHI 5,COUNT
    // loop: TBEGIN 0,0xFF00; BRC 7,loop; L 1,0x700(,6); C 1,0x800(,6); BRC 7,error;
    // AHI 1,1; ST 1,0x700(,6); ST 1,0x800(,6); TEND; BRCT 5,loop
    let usual = format!(
        "A759{COUNT:04X} E5600000FF00 A774FFFD 58106700 59106800 A774000C A71A0001
         50106700 50106800 B2F80000 A756FFED 0000"
    );
    // The same with TBEGINC, and without the branch after it.
    let constrained = format!(
        "A759{COUNT:04X} E5610000FF00 58106700 59106800 A774000C A71A0001
         50106700 50106800 B2F80000 A756FFEF 0000"
    );
    let storage = Arc::new(MainStorage::new(0x1_0000).unwrap());
    let set = Arc::new(FeatureSet::<ZArch>::default().build().unwrap());
    storage.write(0x1D0, &support::wait_psw::<ZArch>(support::DONE)).unwrap();
    let programs = [usual, constrained];
    for (index, program) in programs.iter().enumerate() {
        storage.write(0x2000 + 0x400 * index as u64, &hex(program)).unwrap();
    }
    thread::scope(|scope| {
        for number in 0..CPUS {
            let (storage, set) = (Arc::clone(&storage), Arc::clone(&set));
            scope.spawn(move || {
                let mut cpu = Cpu::new(Arc::clone(&storage), Arc::default(), set);
                // Each CPU has its own prefix area, with the same program new PSW.
                let prefix = 0x4000 + 0x2000 * number as u64;
                storage.write(prefix + 0x1D0, &support::wait_psw::<ZArch>(support::DONE)).unwrap();
                let start = 0x2000 + 0x400 * (number % 2) as u64;
                storage.write(prefix + 0x1A0, &running_psw::<ZArch>(start)).unwrap();
                cpu.set_prefix(prefix);
                // The counters are at 0x3700 and 0x3800 and not in the prefix area.
                cpu.set_control_register(Register::new(0), TRANSACTIONS);
                cpu.set_general_register(6, 0x3000);
                cpu.restart();
                while cpu.run(10_000) == Exit::Budget {}
                assert_eq!(cpu.general_register(5) as u32, 0, "CPU {number}");
            });
        }
    });
    let counter = storage.load::<u32>(0x3800).unwrap();
    assert_eq!(counter, CPUS as u32 * COUNT);
}
