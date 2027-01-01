// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions that use more than one address space.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Esa390, S370, ZArch};
use hh_processor::Processor;
use support::hex;
use support::tables::*;

/// The ASN first table. It contains the address of the ASN second table.
const FIRST_TABLE: u64 = 0x2000;
const SECOND_TABLE: u64 = 0x3000;
const AUTHORITY_TABLE: u64 = 0x3800;
const LINKAGE_TABLE: u64 = 0x4000;
const ENTRY_TABLE: u64 = 0x5000;
/// The dispatchable-unit control table.
const UNIT: u64 = 0x5800;
/// The first and the second section of the linkage stack.
const STACK: u64 = 0x6000;
const NEXT_STACK: u64 = 0x6F80;
/// The address of the programs that the tests call.
const CALLED: u64 = 0x400;

/// The entry-table options for a call with the linkage stack.
const STACKING: u32 = 0x8000_0000;
const IS_64_BIT: u32 = 0x4000_0000;

type Machine<A> = support::Machine<A>;

/// Returns the address of an entry of the ASN second table.
///
/// - `number`: the address-space number.
fn space_entry<A: Tables>(number: u64) -> u64 {
    SECOND_TABLE + number * if A::NAME == "S/370" { 16 } else { 64 }
}

/// Writes consecutive words.
fn write_words<A: Tables>(machine: &Machine<A>, address: u64, words: &[u32]) {
    for (word, address) in words.iter().zip((address..).step_by(4)) {
        machine.write(address, &word.to_be_bytes());
    }
}

/// Adds the bit that selects the largest address mode to an address in a register.
fn with_mode<A: Tables>(address: u64) -> u64 {
    match A::NAME {
        "S/370" => address,
        "ESA/390" => address | 0x8000_0000,
        _ => address | 1,
    }
}

/// Makes the entry with a number in the entry table.
///
/// - `index`: the number. All calls start at [`CALLED`] in the supervisor state.
/// - `space`: the address-space number.
/// - `options`: the options. They do not exist in S/370.
fn set_entry<A: Tables>(machine: &Machine<A>, index: u64, space: u32, options: u32) {
    let authority = 0x8000_0000 | space;
    let address = CALLED as u32;
    let entry = space_entry::<A>(space.into()) as u32;
    match A::NAME {
        "S/370" => {
            write_words(machine, ENTRY_TABLE + 16 * index, &[authority, address, 0x77, 0]);
        }
        "ESA/390" => {
            let words = [authority, address | 0x8000_0000, 0x77, 0, options, entry, 0, 0];
            write_words(machine, ENTRY_TABLE + 32 * index, &words);
        }
        _ => {
            let words = [0, address, authority, 0, options | IS_64_BIT, entry, 0, 0x77];
            write_words(machine, ENTRY_TABLE + 32 * index, &words);
        }
    }
}

/// Makes a machine with two address spaces that have the numbers 1 and 2. The first is the
/// primary and the home space, and the second is the secondary space.
fn spaces<A: Tables>() -> Machine<A> {
    let mut machine = machine::<A>();
    write_words(&machine, FIRST_TABLE, &[SECOND_TABLE as u32]);
    machine.write(AUTHORITY_TABLE, &[0xFF; 4]);
    for (number, segments) in [(1, PRIMARY), (2, SECONDARY)] {
        let (_, designation) = A::segment(segments, segments + 0x1000);
        let (high, low) = ((designation >> 32) as u32, designation as u32);
        let linkage = 0x8000_0000 | LINKAGE_TABLE as u32;
        let entry = match A::NAME {
            "S/370" => vec![AUTHORITY_TABLE as u32, 0, low, linkage],
            "ESA/390" => vec![AUTHORITY_TABLE as u32, 0, low, linkage, 0, 7],
            _ => vec![AUTHORITY_TABLE as u32, 0, high, low, 0, 7, linkage],
        };
        write_words(&machine, space_entry::<A>(number), &entry);
    }
    write_words(&machine, LINKAGE_TABLE, &[ENTRY_TABLE as u32]);
    write_words(&machine, UNIT, &[space_entry::<A>(1) as u32]);
    let linkage =
        if A::NAME == "S/370" { 0x8000_0000 | LINKAGE_TABLE } else { space_entry::<A>(1) };
    let controls = [
        (2, UNIT),
        (3, 0xFFFF_0002),
        (4, 1),
        (5, linkage),
        (14, 0x8_0000 | FIRST_TABLE >> 12),
        (15, STACK + 8),
    ];
    for (register, value) in controls {
        machine.cpu.set_control_register(Register::new(register), value);
    }
    machine
}

/// Makes a linkage stack. The first section has space for one entry, and the entry in the
/// second section is in two pages.
///
/// - `machine`: the machine.
fn add_stack<A: Tables>(machine: &Machine<A>) {
    let (entry, base, valid): (u32, u32, u64) =
        if A::PSW_SIZE == 16 { (296, 8, 1) } else { (168, 0, 0x8000_0000) };
    let header = (base | 1) << 24;
    write_words(machine, STACK, &[0, 0, header | entry, 0]);
    let trailer = STACK + 16 + u64::from(entry);
    machine.write(trailer, &((NEXT_STACK + 8) | valid).to_be_bytes());
    write_words(machine, NEXT_STACK, &[0, 0, header | entry, 0]);
}

for_each_architecture!(
    a_basic_call_changes_the_address_space,
    a_program_changes_its_address_spaces,
    load_address_space_parameters_sets_the_condition_code,
    moves_use_two_address_spaces,
    a_move_examines_the_given_key,
);

mod generic {
    use super::*;

    pub fn a_basic_call_changes_the_address_space<A: Tables>() {
        let mut machine = spaces::<A>();
        set_entry(&machine, 1, 2, 0);
        // L 7,0(9); EPAR 5; ESAR 6; LR 8,4; PT 3,14
        machine.write_hex(CALLED, "5870 9000 B226 0050 B227 0060 1884 B228 003E");
        // PC 1; L 10,0(9); EPAR 11; ESAR 12
        let program = "B218 0001 58A0 9000 B226 00B0 B227 00C0";
        assert_eq!(run(&mut machine, 0, program), []);
        assert_eq!([7, 5, 6].map(|r| machine.gr(r)), [0xD000, 2, 1]);
        assert_eq!([10, 11, 12].map(|r| machine.gr(r)), [0xC000, 1, 1]);
        // The parameter, and the old key mask with the old address-space number.
        assert_eq!([8, 3].map(|r| machine.gr(r)), [0x77, 0xFFFF_0001]);

        // The tables have no such entries.
        assert_eq!(run(&mut machine, 0, "B218 0004"), [0x23]);
        machine.write_hex(LINKAGE_TABLE + 4, "8000 0000");
        assert_eq!(run(&mut machine, 0, "B218 0104"), [0x22]);
        let number = if A::PSW_SIZE == 16 { 0xAE } else { 0x92 };
        assert_eq!(machine.read(number, 2), hex("0104"));
    }

    pub fn a_program_changes_its_address_spaces<A: Tables>() {
        let mut machine = spaces::<A>();
        // LA 5,1; SSAR 5; ESAR 6; LA 5,2; SSAR 5; ESAR 7; LA 5,3; SSAR 5
        let program = "4150 0001 B225 0050 B227 0060 4150 0002 B225 0050 B227 0070 4150 0003";
        write_words(&machine, space_entry::<A>(3), &[0x8000_0000]);
        assert_eq!(run(&mut machine, 0, &format!("{program} B225 0050")), [0x21]);
        assert_eq!([6, 7].map(|r| machine.gr(r)), [1, 2]);
        // The authority table does not permit the use as the secondary space.
        machine.write(AUTHORITY_TABLE, &[0x80]);
        assert_eq!(run(&mut machine, 0, program), [0x25]);
    }

    pub fn load_address_space_parameters_sets_the_condition_code<A: Tables>() {
        let mut machine = spaces::<A>();
        write_words(&machine, space_entry::<A>(3), &[0x8000_0000]);
        // The key mask, the secondary space, the authorization index and the primary space.
        for (parameters, condition, spaces) in [
            ("F000 0001 0003 0002", 0, [2, 1]),
            ("F000 0001 0003 0003", 1, [1, 2]),
            ("F000 0003 0003 0002", 2, [1, 2]),
        ] {
            machine.write_hex(0x600, parameters);
            machine.cpu.set_control_register(Register::new(3), 0xFFFF_0002_u64);
            machine.cpu.set_control_register(Register::new(4), 1_u64);
            // LA 1,0; LASP 600,2; BC 8,21C; LA 1,1; BC 4,21C; LA 1,2; NOPR; EPAR 5; ESAR 6
            let program = "4110 0000 E500 0600 0002 4780 021C 4110 0001 4740 021C 4110 0002 \
                           0700 B226 0050 B227 0060";
            assert_eq!(run(&mut machine, 0, program), []);
            assert_eq!(machine.gr(1), condition);
            assert_eq!([5, 6].map(|r| machine.gr(r)), spaces);
        }
    }

    pub fn moves_use_two_address_spaces<A: Tables>() {
        let mut machine = spaces::<A>();
        machine.write_hex(DATA, "0102 0304 0506 0708");
        machine.write_hex(DATA + 0x1000, "1112 1314 1516 1718");
        machine.cpu.set_register(Register::new(5), 4_u64);
        machine.cpu.set_register(Register::new(6), 0_u64);
        // MVCP 100(5,9),0(9),6; MVCS 200(5,9),4(9),6. The second frame is the one that the
        // secondary space has at C000.
        assert_eq!(run(&mut machine, 0, "DA56 9100 9000 DB56 9200 9004"), []);
        assert_eq!(machine.read(DATA + 0x100, 4), hex("1112 1314"));
        assert_eq!(machine.read(DATA + 0x1200, 4), hex("0506 0708"));
        // Condition code 3 tells that the length is more than 256.
        machine.cpu.set_register(Register::new(5), 257_u64);
        // LA 1,0; MVCK 300(5,9),0(9),6; BC 1,*+8; LA 1,1
        let program = "4110 0000 D956 9300 9000 4710 0212 4110 0001";
        assert_eq!(run(&mut machine, 0, program), []);
        assert_eq!(machine.gr(1), 0);
        assert_eq!(machine.read(DATA + 0x300, 8), hex("0102 0304 0506 0708"));
    }

    pub fn a_move_examines_the_given_key<A: Tables>() {
        let mut machine = spaces::<A>();
        machine.cpu.set_register(Register::new(5), 4_u64);
        machine.cpu.set_register(Register::new(6), 0x20_u64);
        machine.cpu.set_control_register(Register::new(3), 0xDFFF_0002_u64);
        let program = "D956 9300 9000";
        // The supervisor can use all keys, and a problem program only those in the mask.
        assert_eq!(run(&mut machine, 0, program), []);
        let exit = machine.run_with(program, |psw| psw[1] |= 1);
        assert_eq!((exit, machine.take_codes()), (WAIT, vec![2]));
    }
}

/// Calls a program with the linkage stack, and returns.
fn a_stacking_call_saves_the_state<A: Tables>() {
    let mut machine = spaces::<A>();
    add_stack(&machine);
    set_entry(&machine, 1, 2, STACKING);
    // ESTA 0,6 (the program number); IPM 15; L 7,0(9); ST 7,10(9); LA 5,0; LA 15,15; PR
    let called = "4160 0002 B24A 0006 B222 00F0 5870 9000 5070 9010 4150 0000 0101";
    machine.write_hex(CALLED, called);
    machine.cpu.set_register(Register::new(5), 0x55_u64);
    // PC 1; L 7,0(9); EPAR 8; ESAR 10
    let program = "B218 0001 5870 9000 B226 0080 B227 00A0";
    assert_eq!(run(&mut machine, 0, program), []);
    // The called space, the number of the program, and condition code 1.
    let mode = if A::PSW_SIZE == 16 { 0x8000_0000 } else { 0 };
    assert_eq!([0, 1].map(|r| machine.gr(r)), [0x0002_0007, mode | 1]);
    assert_eq!(machine.gr(15) >> 28, 1);
    // The return restores the registers 2 to 14, and the address spaces.
    assert_eq!([5, 7, 8, 10].map(|r| machine.gr(r)), [0x55, 0xC000, 1, 2]);
    assert_eq!(machine.read(DATA + 0x1010, 4), hex("0000 D000"));
    let stack: u64 = machine.cpu.control_register(Register::new(15));
    assert_eq!(stack, STACK + 8);
    assert_eq!(machine.read(STACK + 12, 2), [0, 0]);
}

#[test]
fn stacking_calls_save_the_state() {
    a_stacking_call_saves_the_state::<Esa390>();
    a_stacking_call_saves_the_state::<ZArch>();
}

/// Puts entries on the linkage stack until it is full, and removes them.
fn the_stack_uses_more_than_one_section<A: Tables>() {
    let mut machine = spaces::<A>();
    add_stack(&machine);
    let size = if A::PSW_SIZE == 16 { 296 } else { 168 };
    machine.cpu.set_register(Register::new(3), with_mode::<A>(0x21E));
    machine.cpu.set_register(Register::new(4), with_mode::<A>(0x21A));
    // LA 5,1; BAKR 3,0; LA 5,2; BAKR 4,0; LA 5,3; EREG 5,5; PR; at 21A: LR 15,5; PR;
    // at 21E: LR 7,5
    let program = "4150 0001 B240 0030 4150 0002 B240 0040 4150 0003 B249 0055 0101 18F5 0101 \
                   1875";
    assert_eq!(run(&mut machine, 0, program), []);
    // The second section contained the second entry, at the start of the next page.
    assert_eq!([15, 7].map(|r| machine.gr(r)), [2, 1]);
    let back = machine.read(NEXT_STACK, 8);
    assert_eq!(u16::from_be_bytes([back[6], back[7]]) & !1, (STACK + 8 + size) as u16);

    // The third entry does not fit.
    let program = "B240 0030 B240 0030 B240 0030";
    assert_eq!(run(&mut machine, 0, program), [0x30]);
}

#[test]
fn the_stack_has_sections() {
    the_stack_uses_more_than_one_section::<Esa390>();
    the_stack_uses_more_than_one_section::<ZArch>();
}

#[test]
fn a_stack_that_is_not_correct_causes_an_exception() {
    let (header, branch) = (STACK + 8, STACK + 8 + 296);
    // The address of a byte, its contents, and the interruption code of BAKR and of PR.
    for (byte, value, code, program) in [
        (branch + 15, 0, 0x30, "B240 0030 B240 0030"),
        (header + 3, 4, 0x32, "B240 0030"),
        (STACK + 7, 0, 0x31, "0101"),
        (header, 0x89, 0x34, "0101"),
        (header, 0x0E, 0x33, "0101"),
    ] {
        let mut machine = spaces::<ZArch>();
        add_stack(&machine);
        machine.write(byte, &[value]);
        assert_eq!(run(&mut machine, 0, program), [code], "{byte:X}");
    }
    // A return is not possible from the home space.
    let mut machine = spaces::<ZArch>();
    add_stack(&machine);
    assert_eq!(run(&mut machine, HOME_MODE, "0101"), [0x13]);
}

#[test]
fn a_program_changes_data_on_the_stack() {
    let mut machine = spaces::<ZArch>();
    add_stack(&machine);
    machine.cpu.set_register(Register::new(3), with_mode::<ZArch>(0x300));
    machine.cpu.set_register(Register::new(6), 0x1122_u64);
    machine.cpu.set_register(Register::new(7), 0x3344_u64);
    // BAKR 3,0; MSTA 6; LA 2,3; ESTA 4,2; LA 2,4; ESTA 10,2; LA 2,6; ESTA 8,2
    let program = "B240 0030 B247 0060 4120 0003 B24A 0042 4120 0004 B24A 00A2 4120 0006 \
                   B24A 0082";
    assert_eq!(run(&mut machine, 0, program), [6]);
    assert_eq!([4, 5].map(|r| machine.gr(r)), [0x1122, 0x3344]);
    // The return PSW.
    assert_eq!(machine.cpu.general_register(11), 0x300);
    assert_eq!(machine.cpu.general_register(10), 0x0400_0001_8000_0000);
}

#[test]
fn instance_numbers_identify_address_spaces() {
    let mut machine = spaces::<ZArch>();
    machine.cpu.set_control_register(Register::new(0), ZArch::CONTROL | 0x8_0000);
    write_words(&machine, space_entry::<ZArch>(2) + 44, &[9]);
    machine.cpu.set_register(Register::new(5), 9_u64 << 32 | 2);
    machine.cpu.set_register(Register::new(6), 8_u64 << 32 | 2);
    // SSAIR 5; ESAIR 7; SSAIR 6
    assert_eq!(run(&mut machine, 0, "B99F 0050 B99B 0070 B99F 0060"), [0x2F]);
    assert_eq!(machine.cpu.general_register(7), 9 << 32 | 2);
    assert_eq!(machine.read(0xA0, 1), [0x10]);
}

/// Branches to a subspace and back. The access list has one entry, for address space 2.
fn a_branch_selects_a_subspace<A: Tables>() {
    let mut machine = spaces::<A>();
    let word = if A::PSW_SIZE == 16 { 12 } else { 8 };
    let entry = space_entry::<A>(2);
    let bits = machine.read(entry + word + 2, 1)[0];
    machine.write(entry + word + 2, &[bits | 2]);
    write_words(&machine, UNIT + 16, &[0x5900]);
    write_words(&machine, 0x5900, &[0x8000_0000, 0, 0, 0, 0x8000_0000, 0, 0, 0]);
    write_words(&machine, 0x5920, &[0, 0, entry as u32, 7]);
    let (first, second) = (with_mode::<A>(0x208) & !1, with_mode::<A>(0x212) & !1);
    machine.cpu.set_register(Register::new(5), first);
    machine.cpu.set_register(Register::new(6), second);
    machine.cpu.set_access_register(Register::new(5), 2);
    machine.cpu.set_access_register(Register::new(6), 0);
    // BSG 3,5; BCR 0,0; BCR 0,0; at 208: L 7,0(9); BSG 4,6; BCR 0,0; at 212: L 8,0(9)
    let program = "B258 0035 0700 0700 5870 9000 B258 0046 0700 5880 9000";
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!([7, 8].map(|r| machine.gr(r)), [0xD000, 0xC000]);
    assert_eq!(u64::from(machine.gr(3)), with_mode::<A>(0x204) & !1);
    // The table keeps the last subspace, but the program does not use it.
    assert_eq!(machine.read(UNIT + 4, 4), (entry as u32).to_be_bytes());
}

#[test]
fn branches_select_subspaces() {
    a_branch_selects_a_subspace::<Esa390>();
    a_branch_selects_a_subspace::<ZArch>();
}

/// Starts a program with less authority, and returns from it.
fn a_branch_changes_the_authority<A: Tables>() {
    let mut machine = spaces::<A>();
    // The key 1 and its bit in the key mask.
    machine.cpu.set_register(Register::new(5), 0x4000_0010_u64);
    machine.cpu.set_register(Register::new(6), with_mode::<A>(0x208) & !1);
    // BSA 5,6; BC 15,20E; at 208: BSA 0,0; NOPR; at 20E: LA 7,7; LRA 8,0(9)
    let program = "B25A 0056 47F0 020E B25A 0000 0700 4170 0007 B180 9000";
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!(machine.gr(7), 7);
    let keys: u64 = machine.cpu.control_register(Register::new(3));
    assert_eq!(keys & 0xFFFF_0000, 0xFFFF_0000);
    // The program with less authority is a problem program.
    assert_eq!(run(&mut machine, 0, "B25A 0056 47F0 020E B180 9000"), [2]);
}

#[test]
fn branches_change_the_authority() {
    a_branch_changes_the_authority::<Esa390>();
    a_branch_changes_the_authority::<ZArch>();
}

/// Copies a page, and examines the condition codes for a page that is not available.
fn move_page_copies_a_page<A: Tables>() {
    let mut machine = spaces::<A>();
    machine.write(DATA, &[0xA5; 0x1000]);
    machine.cpu.set_register(Register::new(5), DATA + 0x2123);
    machine.cpu.set_register(Register::new(6), DATA + 0x10);
    // LA 0,100; MVPG 5,6; IPM 1
    let program = "4100 0100 B254 0056 B222 0010";
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!(machine.gr(1) >> 28, 0);
    assert_eq!(machine.read(DATA + 0x2000, 0x1000), [0xA5; 0x1000]);
    for (page, condition) in [(DATA + 0x2000, 1), (DATA, 2)] {
        set_page(&machine, PRIMARY, page, page | A::INVALID);
        machine.cpu.purge_lookaside();
        assert_eq!(run(&mut machine, 0, program), []);
        assert_eq!(machine.gr(1) >> 28, condition);
    }
    // Without the option, an interruption tells the registers.
    assert_eq!(run(&mut machine, 0, "4100 0000 B254 0056"), [0x11]);
    assert_eq!(machine.read(0xA2, 1), [0x56]);
}

#[test]
fn move_page_uses_the_tables() {
    move_page_copies_a_page::<Esa390>();
    move_page_copies_a_page::<ZArch>();
}

#[test]
fn optional_specifications_select_keys_and_spaces() {
    let mut machine = spaces::<ZArch>();
    machine.write(DATA + 0x1000, &[0x3C; 0x1000]);
    // The first operand is in the primary space, and the second is in the secondary space.
    machine.cpu.set_register(Register::new(0), 0x0001_0081_u64);
    machine.cpu.set_register(Register::new(5), 5000_u64);
    // MVCOS 800(9),0(9),5; IPM 1. The first operand continues in the next page.
    let program = "C850 9800 9000 B222 0010";
    machine.write(DATA, &[0; 0x1000]);
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!(machine.gr(1) >> 28, 3);
    assert_eq!(machine.read(DATA + 0x800, 0x1000), [0x3C; 0x1000]);
    assert_eq!(machine.read(DATA + 0x7FF, 1), [0]);

    // The instruction changes no bytes if the second page is invalid.
    machine.write(DATA + 0x800, &[0; 0x800]);
    set_page(&machine, PRIMARY, DATA + 0x1000, ZArch::INVALID);
    machine.cpu.purge_lookaside();
    assert_eq!(run(&mut machine, 0, program), [0x11]);
    assert_eq!(machine.read(DATA + 0x800, 0x800), [0; 0x800]);
}
