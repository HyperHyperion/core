// SPDX-License-Identifier: QPL-1.0

//! Tests of address translation, and of the instructions that manage it.

mod support;

use std::sync::Arc;
use std::thread;

use hh_cpu::format::Register;
use hh_cpu::{Cpu, Esa390, FeatureSet, S370, ZArch};
use hh_processor::Processor;
use support::tables::*;
use support::{Machine, hex};

/// Locks and unlocks a page.
///
fn lock_page<A: Tables>() {
    let mut machine = machine::<A>();
    let entry = PRIMARY + 0x1000 + (DATA >> 12) * A::ENTRY as u64;
    set_page(&machine, PRIMARY, DATA, DATA + 0x2000);
    set_page(&machine, PRIMARY, DATA + 0x1000, DATA | A::INVALID);
    // LA 2,18(9); LA 0,200; LKPG 1,2; IPM 3; LKPG 4,2; IPM 5
    let lock = "4120 9018 4100 0200 B262 0012 B222 0030 B262 0042 B222 0050";
    assert_eq!(run(&mut machine, 0, lock), []);
    assert_eq!((machine.gr(1), machine.gr(4)), (DATA as u32 + 0x2018, 0));
    assert_eq!([3, 5].map(|register| machine.gr(register) >> 28), [0, 1]);
    assert_eq!(machine.read(entry, A::ENTRY), A::page(DATA + 0x2001));

    // SR 0,0; LKPG 4,2; IPM 3; LKPG 4,2; IPM 5
    let unlock = "1B00 B262 0042 B222 0030 B262 0042 B222 0050";
    assert_eq!(run(&mut machine, 0, unlock), []);
    assert_eq!([3, 5].map(|register| machine.gr(register) >> 28), [0, 1]);
    assert_eq!(machine.read(entry, A::ENTRY), A::page(DATA + 0x2000));

    // An invalid page, and an address that is not in the tables.
    machine.cpu.set_register(Register::new(2), DATA + 0x1000);
    machine.cpu.set_register(Register::new(6), 0x7000_0000u64);
    // LA 0,200; LKPG 4,2; IPM 3; LKPG 4,6; IPM 5; LA 0,100; LKPG 4,2
    let invalid = "4100 0200 B262 0042 B222 0030 B262 0046 B222 0050 4100 0100 B262 0042";
    assert_eq!(run(&mut machine, 0, invalid), [6]);
    assert_eq!([3, 5].map(|register| machine.gr(register) >> 28), [3, 3]);
    // The instruction needs address translation.
    machine.run("B262 0042");
    assert_eq!(machine.take_codes(), [0x13]);
}

#[test]
fn one_cpu_can_lock_a_page() {
    lock_page::<Esa390>();
    lock_page::<ZArch>();
}

for_each_architecture!(
    operands_use_the_tables,
    an_invalid_page_causes_an_interruption,
    an_operand_can_cross_two_pages,
    the_secondary_space_has_different_tables,
    saved_results_stay_until_a_purge,
    load_real_address_reads_the_tables,
);

mod generic {
    use super::*;

    pub fn operands_use_the_tables<A: Tables>() {
        let mut machine = machine::<A>();
        set_page(&machine, PRIMARY, DATA, DATA + 0x2000);
        machine.write_hex(DATA + 0x2000, "1234 5678");
        // L 1,0(9); ST 1,4(9); MVC 8(4,9),4(9)
        assert_eq!(run(&mut machine, 0, "5810 9000 5010 9004 D203 9008 9004"), []);
        assert_eq!(machine.gr(1), 0x1234_5678);
        assert_eq!(machine.read(DATA + 0x2000, 12), hex("1234 5678 1234 5678 1234 5678"));
        assert_eq!(machine.read(DATA, 8), hex("0000 C000 0000 0000"));
    }

    pub fn an_invalid_page_causes_an_interruption<A: Tables>() {
        let mut machine = machine::<A>();
        set_page(&machine, PRIMARY, DATA, DATA | A::INVALID);
        // LA 1,1; ST 1,4(9)
        assert_eq!(run(&mut machine, 0, "4110 0001 5010 9004"), [0x11]);
        // The address of the page, and not the address of the operand.
        let (at, length) = if A::PSW_SIZE == 16 { (0xA8, 8) } else { (0x90, 4) };
        let address = machine.read(at, length);
        assert_eq!(address[length - 2] & 0xF0, 0xC0);
        // The old PSW contains the address of the instruction, and not of the next one.
        assert_eq!(*machine.read(A::PROGRAM.old, A::PSW_SIZE).last().unwrap(), 4);
        // The instruction completes after the control program makes the page valid.
        set_page(&machine, PRIMARY, DATA, DATA);
        assert_eq!(run(&mut machine, 0, "4110 0001 5010 9004"), []);
        assert_eq!(machine.read(DATA + 4, 4), hex("0000 0001"));
    }

    pub fn an_operand_can_cross_two_pages<A: Tables>() {
        let mut machine = machine::<A>();
        set_page(&machine, PRIMARY, DATA + 0x1000, DATA + 0x3000);
        machine.write_hex(DATA, "0102 0304 0506 0708");
        // LA 3,FFC(9); MVC 0(8,3),0(9); L 1,2(3)
        let program = "4130 9FFC D207 3000 9000 5810 3002";
        assert_eq!(run(&mut machine, 0, program), []);
        assert_eq!(machine.gr(1), 0x0304_0506);
        assert_eq!(machine.read(DATA + 0xFFC, 8), hex("0102 0304 0000 D000"));
        assert_eq!(machine.read(DATA + 0x3000, 4), hex("0506 0708"));

        // The instruction changes no bytes if the second page is invalid.
        set_page(&machine, PRIMARY, DATA + 0x1000, DATA | A::INVALID);
        machine.write(DATA + 0xFFC, &[0xFF; 4]);
        machine.cpu.purge_lookaside();
        assert_eq!(run(&mut machine, 0, program), [0x11]);
        assert_eq!(machine.read(DATA + 0xFFC, 4), [0xFF; 4]);
    }

    pub fn the_secondary_space_has_different_tables<A: Tables>() {
        let mut machine = machine::<A>();
        // L 1,0(9); SAC 100; L 2,0(9); IAC 4; SAC 0; L 3,0(9)
        let program = "5810 9000 B219 0100 5820 9000 B224 0040 B219 0000 5830 9000";
        assert_eq!(run(&mut machine, 0, program), []);
        assert_eq!([1, 2, 3].map(|r| machine.gr(r)), [0xC000, 0xD000, 0xC000]);
        assert_eq!(machine.gr(4) & 0xFF00, 0x100);
        // An interruption for the secondary space.
        set_page(&machine, SECONDARY, DATA, A::INVALID);
        machine.cpu.purge_lookaside();
        assert_eq!(run(&mut machine, SECONDARY_MODE, "5810 9000"), [0x11]);
        let indication = if A::PSW_SIZE == 16 { 0xAF } else { 0x90 };
        let expected = if A::PSW_SIZE == 16 { 2 } else { 0x80 };
        assert_eq!(machine.read(indication, 1)[0] & 0x83, expected);
    }

    pub fn saved_results_stay_until_a_purge<A: Tables>() {
        let mut machine = machine::<A>();
        let entry = PRIMARY + 0x1000 + (DATA >> 12) * A::ENTRY as u64;
        machine.cpu.set_register(Register::new(8), entry);
        machine.cpu.set_register(Register::new(7), PRIMARY + 0x1000);
        // The program copies the next page-table entry, and then purges with PTLB:
        // L 1,0(9); MVC 0(n,8),n(8); PTLB; L 2,0(9); IPTE 7,9; L 3,0(9)
        let size = A::ENTRY;
        let program = format!(
            "5810 9000 D2{:02X} 8000 8{:03X} B20D 0000 5820 9000 B221 0079 5830 9000",
            size - 1,
            size
        );
        assert_eq!(run(&mut machine, 0, &program), [0x11]);
        assert_eq!((machine.gr(1), machine.gr(2)), (0xC000, 0xD000));
        assert_eq!(machine.read(entry, size), A::page((DATA + 0x1000) | A::INVALID));
    }

    pub fn load_real_address_reads_the_tables<A: Tables>() {
        let mut machine = machine::<A>();
        set_page(&machine, PRIMARY, DATA, DATA + 0x2000);
        set_page(&machine, PRIMARY, DATA + 0x1000, A::INVALID);
        // LRA 1,4(9); IPM 4; LA 3,FFF(9); LRA 2,9(3); IPM 5. LRA also operates with
        // translation off.
        let program = "B110 9004 B222 0040 4130 9FFF B120 3009 B222 0050";
        machine.run(if A::NAME == "S/370" { "B110 9004 4130 9FFF B120 3009" } else { program });
        assert_eq!(machine.take_codes(), [1]);
        assert_eq!(machine.gr(1), 0xE004);
        // The address of the invalid page-table entry, with condition code 2.
        assert_eq!(u64::from(machine.gr(2)), PRIMARY + 0x1000 + 13 * A::ENTRY as u64);
        if A::NAME != "S/370" {
            assert_eq!((machine.gr(4) >> 28, machine.gr(5) >> 28), (0, 2));
        }
    }
}

#[test]
fn a_protected_page_does_not_accept_stores() {
    fn examine<A: Tables>() {
        let mut machine = machine::<A>();
        set_page(&machine, PRIMARY, DATA, DATA | A::PROTECTED);
        // L 1,0(9); TPROT 0(9),0; IPM 4; ST 1,4(9)
        let program = "5810 9000 E501 9000 0000 B222 0040 5010 9004";
        assert_eq!(run(&mut machine, 0, program), [4]);
        assert_eq!((machine.gr(1), machine.gr(4) >> 28), (0xC000, 1));
        assert_eq!(machine.read(DATA + 4, 4), [0; 4]);
    }
    examine::<Esa390>();
    examine::<ZArch>();
}

#[test]
fn moves_find_that_two_virtual_pages_have_one_frame() {
    let mut machine = machine::<ZArch>();
    set_page(&machine, PRIMARY, DATA + 0x1000, DATA);
    machine.write_hex(DATA, "FF");
    // The target is one byte after the source, in the same frame. Thus MVC copies the
    // first byte to all others: LA 3,FFF(9); MVC 2(9,3),0(9)
    assert_eq!(run(&mut machine, 0, "4130 9FFF D208 3002 9000"), []);
    assert_eq!(machine.read(DATA, 11), hex("FFFF FFFF FFFF FFFF FFFF 00"));
}

#[test]
fn home_space_supplies_instructions_and_operands() {
    let mut machine = machine::<ZArch>();
    machine.cpu.set_control_register(Register::new(13), SECONDARY);
    // L 1,0(9); SAC 0; L 2,0(9)
    assert_eq!(run(&mut machine, HOME_MODE, "5810 9000 B219 0000 5820 9000"), []);
    assert_eq!((machine.gr(1), machine.gr(2)), (0xD000, 0xC000));
}

/// Makes an access list with one entry for the secondary address space, and sets access
/// register 9 to select it.
///
/// - `machine`: the machine.
fn add_access_list<A: Tables>(machine: &mut Machine<A>) {
    const BLOCK: u64 = 0x2000;
    const LIST: u64 = 0x2080;
    const SPACE: u64 = 0x2100;
    machine.write(BLOCK + 16, &(LIST as u32).to_be_bytes());
    // Entry 2, with the sequence numbers 5 and 7.
    machine.write(LIST, &[0xFF; 0x80]);
    machine.write_hex(LIST + 0x20, "0005 0000 0000 0000 0000 2100 0000 0007");
    machine.write(SPACE, &[0; 64]);
    let (_, designation) = A::segment(SECONDARY, SECONDARY + 0x1000);
    machine.write(SPACE + 8, &designation.to_be_bytes()[8 - A::ENTRY..]);
    machine.write_hex(SPACE + 20, "0000 0007");
    machine.cpu.set_control_register(Register::new(2), BLOCK);
    machine.cpu.set_access_register(Register::new(9), 0x0005_0002);
}

#[test]
fn access_registers_select_address_spaces() {
    fn examine<A: Tables>() {
        let mut machine = machine::<A>();
        add_access_list(&mut machine);
        // LR 3,9; L 1,0(9); L 2,0(3); MVC 4(4,9),0(3); CPYA 3,9; L 4,0(3)
        let program = "1839 5810 9000 5820 3000 D203 9004 3000 B24D 0039 5840 3000";
        assert_eq!(run(&mut machine, ACCESS_REGISTER_MODE, program), []);
        assert_eq!([1, 2, 4].map(|r| machine.gr(r)), [0xD000, 0xC000, 0xD000]);
        assert_eq!(machine.read(DATA + 0x1004, 4), hex("0000 C000"));

        for (token, code) in
            [(0x8005_0002, 0x28), (0x0005_0001, 0x29), (0x0005_0102, 0x29), (0x0006_0002, 0x2A)]
        {
            machine.cpu.set_access_register(Register::new(9), token);
            assert_eq!(run(&mut machine, ACCESS_REGISTER_MODE, "5810 9000"), [code]);
            // The interruption for an incorrect token does not store the register number.
            let register = if code == 0x28 { 0 } else { 9 };
            assert_eq!(machine.read(0xA0, 1), [register]);
        }

        // An entry that does not permit stores.
        machine.cpu.set_access_register(Register::new(9), 0x0005_0002);
        machine.write_hex(0x20A0, "0205");
        machine.cpu.purge_access_list();
        // L 1,0(9); ST 1,0(9)
        assert_eq!(run(&mut machine, ACCESS_REGISTER_MODE, "5810 9000 5010 9000"), [4]);
    }
    examine::<Esa390>();
    examine::<ZArch>();
}

#[test]
fn test_access_examines_a_token() {
    let mut machine = machine::<ZArch>();
    add_access_list(&mut machine);
    // TAR 9,0; IPM 1; TAR 10,0; IPM 2; TAR 11,0; IPM 3
    machine.cpu.set_access_register(Register::new(11), 0x0006_0002);
    let program = "B24C 0090 B222 0010 B24C 00A0 B222 0020 B24C 00B0 B222 0030";
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!([1, 2, 3].map(|r| machine.gr(r) >> 28), [1, 0, 3]);
}

#[test]
fn large_segments_have_no_page_table() {
    let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), 0x20_0000);
    machine.cpu.set_control_register(Register::new(0), 0x0080_0000_u64);
    machine.cpu.set_control_register(Register::new(1), PRIMARY);
    machine.write_hex(PRIMARY, "0000 0000 0000 0400 0000 0000 0000 0400 0000 0000 0010 0400");
    machine.write_hex(0x10_1234, "1122 3344");
    machine.cpu.set_register(Register::new(9), 0x10_1234_u64);
    machine.cpu.set_register(Register::new(8), 0x20_1234_u64);
    // L 1,0(9); L 2,0(8); ST 2,4(8); LRA 3,0(8)
    let program = "5810 9000 5820 8000 5020 8004 B130 8000";
    assert_eq!(run(&mut machine, 0, program), []);
    assert_eq!([1, 2, 3].map(|r| machine.gr(r)), [0, 0x1122_3344, 0x10_1234]);
    assert_eq!(machine.read(0x10_1238, 4), hex("1122 3344"));
}

#[test]
fn invalidate_table_entry_changes_a_segment() {
    let mut machine = machine::<ZArch>();
    machine.cpu.set_register(Register::new(7), PRIMARY);
    machine.cpu.set_register(Register::new(8), 0x10_0000_u64);
    machine.write_hex(PRIMARY + 8, "0000 0000 0000 9000 0000 0000 0000 9000");
    // IDTE 7,0,8: one more entry after the entry for 1M
    machine.cpu.set_register(Register::new(8), 0x10_0001_u64);
    assert_eq!(run(&mut machine, 0, "B98E 0078"), []);
    assert_eq!(machine.read(PRIMARY + 8, 16), hex("0000 0000 0000 9020 0000 0000 0000 9020"));
    // LPTEA 1,0,9,0 finds the page-table entry.
    assert_eq!(run(&mut machine, 0, "B9AA 0019"), []);
    assert_eq!(machine.gr(1), 0x9060);
}

#[test]
fn frame_management_sets_keys_and_clears_frames() {
    let mut machine = machine::<ZArch>();
    machine.write(DATA, &[0xFF; 0x1000]);
    // Set the key A0 and write zeros: PFMF 1,9; ISKE 2,9
    machine.cpu.set_register(Register::new(1), 0x0003_00A0_u32);
    assert_eq!(run(&mut machine, 0, "B9AF 0019 B229 0029"), []);
    assert_eq!(machine.gr(2) & 0xFE, 0xA0);
    assert_eq!(machine.read(DATA, 0x1000), [0; 0x1000]);
    assert_eq!(machine.read(DATA + 0x1000, 4), hex("0000 D000"));
}

#[test]
fn invalidate_page_reaches_all_cpus() {
    const ROUNDS: u32 = 200;
    let first = machine::<ZArch>();
    let Machine { mut cpu, storage, .. } = first;
    let instructions = Arc::new(FeatureSet::default().build().unwrap());
    let mut other =
        Cpu::<ZArch>::new(Arc::clone(&storage), Arc::default(), Arc::clone(&instructions));
    for control in [0, 1] {
        let register = Register::new(control);
        other.set_control_register(register, cpu.control_register::<u64>(register));
    }
    other.set_register(Register::new(9), DATA);

    // The second CPU writes to the page again and again. A program interruption restarts
    // the program, until the first CPU sets the word at D000.
    // AHI 1,1; ST 1,4(9); CLI 0xD000(6),0; BRC 8,*-12
    storage.write(0x1000, &hex("A71A 0001 5010 9004 9500 6000 A784 FFFA B2B2 0300")).unwrap();
    other.set_register(Register::new(6), DATA + 0x1000);
    let psw = |mask: &str, address: &str| hex(&format!("{mask} 0001 8000 0000 {address:0>16}"));
    storage.write(0x300, &psw("0002", "D0")).unwrap();
    storage.write(DATA + 0x1000, &[0]).unwrap();
    storage.write(0x1A0, &psw("0400", "1000")).unwrap();
    storage.write(0x1D0, &psw("0400", "1000")).unwrap();
    other.restart();

    thread::scope(|scope| {
        let running = scope.spawn(move || other.run(u64::MAX));
        cpu.set_register(Register::new(7), PRIMARY + 0x1000);
        for round in 0..ROUNDS {
            // IPTE 7,9. After it, the other CPU cannot write to the frame.
            storage.write(0x200, &hex("B221 0079")).unwrap();
            storage.write(0x1A0, &psw("0000", "200")).unwrap();
            cpu.restart();
            cpu.run(2);
            storage.write(DATA + 4, &round.to_be_bytes()).unwrap();
            thread::yield_now();
            assert_eq!(storage.load::<u32>(DATA + 4).unwrap(), round);
            storage.write(PRIMARY + 0x1000 + 12 * 8, &DATA.to_be_bytes()).unwrap();
        }
        storage.write(DATA + 0x1000, &[1]).unwrap();
        assert_eq!(running.join().unwrap(), WAIT);
    });
}
