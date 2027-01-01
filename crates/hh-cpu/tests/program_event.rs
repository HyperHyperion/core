// SPDX-License-Identifier: QPL-1.0

//! Tests of program-event recording.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, START};

/// The events, as bits of control register 9.
const BRANCH: u64 = 0x8000_0000;
const FETCH: u64 = 0x4000_0000;
const STORE: u64 = 0x2000_0000;
const KEY_OR_REGISTER: u64 = 0x1000_0000;
const REAL_STORE: u64 = 0x0800_0000;
const ZERO_ADDRESS: u64 = 0x0400_0000;
const TRANSACTION_END: u64 = 0x0200_0000;
const NULLIFY: u64 = 0x0100_0000;
const BRANCH_INTO_AREA: u64 = 0x0080_0000;
const SUPPRESS: u64 = 0x0040_0000;

/// The program interruption code of an event.
const EVENT: u16 = 0x80;
/// `STOSM 0x7F0,0x40`: permits events.
const PERMIT: &str = "AD4007F0";
/// The address of the instruction after [`PERMIT`].
const FIRST: u64 = START + 4;

/// An area that contains no operand and no instruction of the tests.
const NOWHERE: (u64, u64) = (0xFF0, 0xFF0);

/// Selects events and runs a program until the first interruption. It returns the program
/// interruption codes.
///
/// - `machine`: the machine.
/// - `controls`: the contents of control register 9.
/// - `area`: the contents of the control registers 10 and 11.
/// - `program`: the instructions, as hexadecimal digits.
fn run<A: Arch>(
    machine: &mut Machine<A>,
    controls: u64,
    area: (u64, u64),
    program: &str,
) -> Vec<u16> {
    for (register, value) in [(9, controls), (10, area.0), (11, area.1)] {
        machine.cpu.set_control_register(Register::new(register), value);
    }
    // An operation exception ends a program that has no event.
    machine.run(&format!("{PERMIT} {program} 0000"));
    machine.take_codes()
}

/// The data that an event stores: the event code, the modes, and the instruction address.
///
/// - `machine`: the machine.
fn event<A: Arch>(machine: &Machine<A>) -> (u8, u8, u64) {
    let code = machine.read(0x96, 2);
    let address = machine.read(0x98, if A::PSW_SIZE == 16 { 8 } else { 4 });
    (code[0], code[1], address.iter().fold(0, |value, &byte| value << 8 | u64::from(byte)))
}

/// Returns the address in the old PSW of the program interruption (z/Architecture).
///
/// - `machine`: the machine.
fn old_address(machine: &Machine<ZArch>) -> u64 {
    u64::from_be_bytes(machine.read(0x158, 8).try_into().unwrap())
}

#[test]
fn a_branch_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    // LGHI 1,1; BRC 15,*+6; a halfword that the branch ignores
    let program = "A7190001 A7F40003 0000 0700";
    assert_eq!(run(&mut machine, BRANCH, NOWHERE, program), [EVENT]);
    assert_eq!(event(&machine), (0x80, 0xE0, FIRST + 4));
    assert_eq!((old_address(&machine), machine.gr(1)), (FIRST + 10, 1));
    // BRC 0,*+6 does not branch.
    assert_eq!(run(&mut machine, BRANCH, NOWHERE, "A7040003"), [1]);

    let target = (FIRST + 10, FIRST + 10);
    assert_eq!(run(&mut machine, BRANCH | BRANCH_INTO_AREA, target, program), [EVENT]);
    assert_eq!(run(&mut machine, BRANCH | BRANCH_INTO_AREA, NOWHERE, program), [1]);
}

#[test]
fn an_instruction_in_the_area_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    // LGHI 1,1; LGHI 1,2; LGHI 1,3
    let program = "A7190001 A7190002 A7190003";
    let second = (FIRST + 2, FIRST + 4);
    assert_eq!(run(&mut machine, FETCH, second, program), [EVENT]);
    assert_eq!(event(&machine), (0x40, 0xE0, FIRST + 4));
    assert_eq!((old_address(&machine), machine.gr(1)), (FIRST + 8, 2));
    // The length of the instruction
    assert_eq!(machine.read(0x8D, 1), [4]);

    // The event can also occur before the instruction.
    assert_eq!(run(&mut machine, FETCH | NULLIFY, second, program), [EVENT]);
    assert_eq!(event(&machine), (0x41, 0xE0, FIRST + 4));
    assert_eq!((old_address(&machine), machine.gr(1)), (FIRST + 4, 1));
    assert_eq!(machine.read(0x8D, 1), [0]);

    // The area can contain the last and the first address of storage.
    assert_eq!(run(&mut machine, FETCH, (0x900, FIRST), program), [EVENT]);
    assert_eq!(run(&mut machine, FETCH, (0x900, FIRST - 1), program), [1]);
    // An exception and an event have one interruption. LGHI 1,1; an invalid instruction
    assert_eq!(run(&mut machine, FETCH, (FIRST + 4, FIRST + 4), "A7190001"), [0x81]);
}

#[test]
fn the_target_of_an_execute_instruction_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x340, "A7190007");
    machine.cpu.set_general_register(1, 0);
    // EX 0,0x340
    let target = (0x340, 0x340);
    assert_eq!(run(&mut machine, FETCH | NULLIFY, target, "44000340"), [EVENT]);
    assert_eq!((event(&machine).2, old_address(&machine), machine.gr(1)), (FIRST, FIRST, 0));
    assert_eq!(run(&mut machine, FETCH, target, "44000340"), [EVENT]);
    assert_eq!((event(&machine).2, old_address(&machine)), (FIRST, FIRST + 4));
    assert_eq!(machine.gr(1), 7);
}

#[test]
fn a_store_into_the_area_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    let area = (0x707, 0x707);
    // ST 1,0x704; then an instruction that does not run
    assert_eq!(run(&mut machine, STORE, area, "50100704 A7190009"), [EVENT]);
    assert_eq!(event(&machine), (0x20, 0xE0, FIRST));
    // ST 1,0x708; L 1,0x704; CLC 0x700(16),0x700; STURA 1,2
    machine.cpu.set_general_register(2, 0x704);
    for program in ["50100708", "58100704", "D50F07000700", "B2460012"] {
        assert_eq!(run(&mut machine, STORE, area, program), [1], "{program}");
    }
    // MVC 0x6F8(16),0x720; OI 0x707,0; CS 1,2,0x704, which does not change the operand
    for program in ["D20F06F80720", "96000707", "BA120704"] {
        assert_eq!(run(&mut machine, STORE, area, program), [EVENT], "{program}");
    }
    // A suppressed store is not an event: ST 1,0(3), with an address after main storage
    machine.cpu.set_general_register(3, 0x7FFF_FFF0);
    assert_eq!(run(&mut machine, STORE, (0, u64::MAX), "50103000"), [5]);

    // STURA 1,2 has its own event, and the area does not matter.
    assert_eq!(run(&mut machine, STORE | REAL_STORE, NOWHERE, "B2460012"), [EVENT]);
    assert_eq!(event(&machine).0, 0x28);
}

#[test]
fn a_store_event_identifies_the_address_space() {
    let mut machine = Machine::<ZArch>::new();
    // The segment table at 0x4000 has one entry. The page table at 0x5000 maps the first
    // pages to the same addresses.
    machine.write_hex(0x4000, "0000000000005000");
    for page in 0..16u64 {
        machine.write(0x5000 + 8 * page, &(page << 12).to_be_bytes());
    }
    let load_translation = |machine: &mut Machine<ZArch>, space_events: u64| {
        // The table length of 1 is for a segment table with 512 entries.
        for register in [1, 7, 13] {
            let designation = 0x4000 | if register == 7 { space_events } else { 0 };
            machine.cpu.set_control_register(Register::new(register), designation);
        }
    };
    let area = (0x707, 0x707);
    load_translation(&mut machine, 0);
    machine.cpu.set_control_register(Register::new(0), 0x0400_0000u64);
    // STOSM 0x7F0,0x04; SAC 0x100, for the secondary space; ST 1,0x704
    let program = "AD0407F0 B2190100 50100704";
    assert_eq!(run(&mut machine, STORE, area, program), [EVENT]);
    assert_eq!(event(&machine), (0x20, 0xFA, FIRST + 8));
    // With the control for the address space, the designation must also permit the event.
    let in_space = STORE | 0x0020_0000;
    assert_eq!(run(&mut machine, in_space, area, program), [1]);
    load_translation(&mut machine, 0x80);
    assert_eq!(run(&mut machine, in_space, area, program), [EVENT]);
}

#[test]
fn a_zero_address_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    let clear = |machine: &mut Machine<ZArch>| {
        for register in 0..16 {
            machine.cpu.set_general_register(register, u64::from(register == 3) * 0x700);
        }
    };
    // L 1,0x700(,2); L 1,0x700(2); LG 2,0x700(,2); MVC 0(1,3),0(2); STM 2,3,0x700(2);
    // CLCLE 2,4,0, with the lengths 0x700 and 0
    for program in ["58102700", "58120700", "E32027000004", "D20030002000", "90232700", "A9240000"]
    {
        clear(&mut machine);
        assert_eq!(run(&mut machine, ZERO_ADDRESS, NOWHERE, program)[0], EVENT, "{program}");
        assert_eq!(event(&machine), (0x04, 0xE0, FIRST), "{program}");
    }
    // L 1,0x700; L 1,0(3); LA 1,0(2); BRC 15,*+4; LR 1,2
    for program in ["58100700", "58103000", "41102000", "A7F40002", "1812"] {
        clear(&mut machine);
        assert_eq!(run(&mut machine, ZERO_ADDRESS, NOWHERE, program), [1], "{program}");
    }
    // The event for a store has priority. ST 1,0x700(,2)
    clear(&mut machine);
    let both = ZERO_ADDRESS | STORE;
    assert_eq!(run(&mut machine, both, (0x700, 0x703), "50102700"), [EVENT]);
    assert_eq!(event(&machine).0, 0x20);
}

#[test]
fn a_new_storage_key_is_an_event() {
    let mut machine = Machine::<ZArch>::new();
    machine.cpu.set_general_register(2, 0x3000);
    // SSKE 1,2
    assert_eq!(run(&mut machine, KEY_OR_REGISTER, (0x3FFF, 0x3FFF), "B22B0012"), [EVENT]);
    assert_eq!(event(&machine), (0x10, 0xE0, FIRST));
    assert_eq!(run(&mut machine, KEY_OR_REGISTER, (0x4000, 0x4000), "B22B0012"), [1]);
}

#[test]
fn a_supervisor_call_occurs_before_its_event() {
    let mut machine = Machine::<ZArch>::new();
    machine.write(0x1C0, &support::running_psw::<ZArch>(0x900));
    // SVC 5
    assert_eq!(run(&mut machine, FETCH, (FIRST, FIRST), "0A05"), [EVENT]);
    assert_eq!((event(&machine).2, old_address(&machine)), (FIRST, 0x900));
    assert_eq!(machine.read(0x8A, 2), [0, 5]);
}

#[test]
fn events_abort_a_transaction() {
    let mut machine = Machine::<ZArch>::new();
    machine.cpu.set_control_register(Register::new(0), 1u64 << 55);
    // LGHI 8,0x800; TBEGIN 0(8),0xFF02; BRC 7,*+14; ST 1,0x700; TEND; LGHI 1,5
    let program = "A7890800 E5608000FF02 A7740007 50100700 B2F80000 A7190005";
    let (begin, store, end) = (FIRST + 4, FIRST + 14, FIRST + 18);
    machine.cpu.set_general_register(1, 9);
    assert_eq!(run(&mut machine, STORE, (0x700, 0x700), program), [0x280]);
    assert_eq!(event(&machine), (0x20, 0xE0, store));
    // The transaction restarts after `TBEGIN`, with condition code 3.
    assert_eq!(old_address(&machine), begin + 6);
    assert_eq!(machine.read(0x152, 1)[0] >> 4 & 3, 3);
    assert_eq!(machine.read(0x700, 4), [0; 4]);
    // The event also causes an interruption if the filter applies to the exception.
    // TBEGIN 0,0xFF02; BRC 7,*+4; LGHI 2,0; DR 2,2
    let divide = "E5600000FF02 A7740002 A7290000 1D22";
    let at_divide = (FIRST + 14, FIRST + 14);
    assert_eq!(run(&mut machine, FETCH, at_divide, divide), [0x280]);

    // `TBEGIN` changes the diagnostic block, but only if the control program wants to know.
    assert_eq!(run(&mut machine, STORE, (0x800, 0x8FF), program), [0x280]);
    assert_eq!(event(&machine), (0x20, 0xE0, begin));
    assert_eq!(run(&mut machine, STORE | SUPPRESS, (0x800, 0x8FF), program), [1]);

    let all = BRANCH | FETCH | STORE | ZERO_ADDRESS | NULLIFY;
    let inside = (store, end);
    assert_eq!(run(&mut machine, all | SUPPRESS | TRANSACTION_END, inside, program), [EVENT]);
    assert_eq!(event(&machine), (0x02, 0xE0, end));
    assert_eq!(old_address(&machine), end + 4);
    assert_eq!(machine.read(0x700, 4), [0, 0, 0, 5]);
}

#[test]
fn esa390_stores_31_bits_of_the_address() {
    let mut machine = Machine::<Esa390>::new();
    // LHI 1,7; ST 1,0x704
    let program = "A7180007 50100704";
    assert_eq!(run(&mut machine, STORE | FETCH, (FIRST + 1, 0x704), program), [EVENT]);
    let (code, _, address) = event(&machine);
    assert_eq!((code, address), (0x60, FIRST + 4));
    // The events of z/Architecture do not exist.
    let others = KEY_OR_REGISTER | ZERO_ADDRESS | TRANSACTION_END | NULLIFY;
    machine.cpu.set_general_register(2, 0);
    assert_eq!(run(&mut machine, others, (0, 0x7FFF_FFFF), "58102700 B22B0012"), [1]);
}

#[test]
fn s370_has_events_for_registers() {
    let mut machine = Machine::<S370>::new();
    // The program must be in EC mode.
    let program = "41100007 1822";
    // LA 1,7; LR 2,2
    let codes = |machine: &mut Machine<S370>, registers| {
        machine.cpu.set_general_register(1, 0);
        run(machine, KEY_OR_REGISTER | registers, NOWHERE, program)
    };
    assert_eq!(codes(&mut machine, 0x4000), [EVENT]);
    assert_eq!(event(&machine), (0x10, 0, FIRST));
    assert_eq!(codes(&mut machine, 0xBFFF), [1]);
}
