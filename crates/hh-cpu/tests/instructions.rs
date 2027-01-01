// SPDX-License-Identifier: QPL-1.0

//! Tests that run small guest programs.

mod support;

use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, hex};

/// Runs a program in each architecture and returns registers 0 to 15.
///
/// - `program`: the instructions, as hexadecimal digits.
/// - `data`: hexadecimal digits for address 0x800.
fn in_all(program: &str, data: &str, check: impl Fn(&str, &dyn Fn(usize) -> u32, Vec<u8>)) {
    fn one<A: Arch>(
        program: &str,
        data: &str,
        check: &impl Fn(&str, &dyn Fn(usize) -> u32, Vec<u8>),
    ) {
        let mut machine = Machine::<A>::new();
        machine.write_hex(0x800, data);
        machine.run(program);
        assert_eq!(machine.take_codes(), [1], "{}", A::NAME);
        check(A::NAME, &|register| machine.gr(register), machine.read(0x800, 32));
    }
    one::<S370>(program, data, &check);
    one::<Esa390>(program, data, &check);
    one::<ZArch>(program, data, &check);
}

#[test]
fn loop_adds_numbers() {
    // LA 1,10; SR 2,2; AR 2,1; BCT 1,0x206
    in_all("4110 000A 1B22 1A21 4610 0206", "", |name, gr, _| assert_eq!(gr(2), 55, "{name}"));
}

#[test]
fn storage_operands() {
    // L 1,0x800; AH 1,0x804; ST 1,0x808; LM 15,0,0x800; STCM 15,5,0x810; ICM 2,2,0x800
    let program = "5810 0800 4A10 0804 5010 0808 98F0 0800 BEF5 0810 BF22 0800";
    in_all(program, "1234 5678 FFFF 0000", |name, gr, storage| {
        assert_eq!(gr(1), 0x1234_5677, "{name}");
        assert_eq!((gr(15), gr(0), gr(2)), (0x1234_5678, 0xFFFF_0000, 0x1200));
        assert_eq!(storage[8..12], hex("1234 5677"));
        assert_eq!(storage[16..19], hex("3478 00"));
    });
}

#[test]
fn character_instructions() {
    // MVC 0x801(7),0x800; XC 0x810(4),0x810; CLC 0x800(8),0x808; IPM 3
    let program = "D206 0801 0800 D703 0810 0810 D507 0800 0808 B222 0030";
    in_all(program, "AA00 0000 0000 0000 AAAA AAAA AAAA AABB 0102 0304", |_, gr, storage| {
        // The operands overlap. Thus the first byte goes to all others.
        assert_eq!(storage[..8], [0xAA; 8]);
        assert_eq!(storage[16..20], [0; 4]);
        assert_eq!(gr(3) >> 28, 1);
    });
}

#[test]
fn execute_changes_the_target() {
    // LA 1,3; EX 1,0x20C; BC 15,0x212; MVC 0x800(1),0x808
    let program = "4110 0003 4410 020C 47F0 0212 D200 0800 0808";
    in_all(program, "0000 0000 0000 0000 0102 0304 0506", |_, _, storage| {
        assert_eq!(storage[..5], [1, 2, 3, 4, 0]);
    });
}

#[test]
fn execute_cannot_execute_itself() {
    let mut machine = Machine::<ZArch>::new();
    machine.run("4400 0200");
    assert_eq!(machine.take_codes(), [3]);
}

#[test]
fn shifts() {
    // L 2,0x800; SLA 2,1; IPM 3; L 4,0x800; SRA 4,63; SRDL 6,36 with register 6 = -1.
    let program = "5820 0800 8B20 0001 B222 0030 5840 0800 8A40 003F 5860 0804 8C60 0024";
    in_all(program, "8000 0001 FFFF FFFF", |_, gr, _| {
        // The sign stays, and the overflow sets condition code 3.
        assert_eq!((gr(2), gr(3) >> 28), (0x8000_0002, 3));
        assert_eq!(gr(4), u32::MAX);
        assert_eq!((gr(6), gr(7)), (0, 0x0FFF_FFFF));
    });
}

#[test]
fn overflow_interrupts_only_if_the_mask_permits() {
    let mut machine = Machine::<Esa390>::new();
    machine.write_hex(0x800, "7FFF FFFF 0800 0000");
    machine.run("5820 0800 1A22");
    assert_eq!(machine.take_codes(), [1]);
    // L 1,0x804; SPM 1 turns on the mask.
    machine.run("5810 0804 0410 5820 0800 1A22");
    assert_eq!(machine.take_codes(), [8]);
    assert_eq!(machine.gr(2), 0xFFFF_FFFE);
}

#[test]
fn branch_and_link_formats() {
    /// Runs `BALR 1,0` and `BASR 2,0`, and returns the two registers.
    fn links<A: Arch>() -> (u32, u32) {
        let mut machine = Machine::<A>::new();
        machine.run("0510 0D20");
        (machine.gr(1), machine.gr(2))
    }
    // The 24-bit link of BALR contains the instruction length code.
    assert_eq!(links::<S370>(), (0x4000_0202, 0x0000_0204));
    assert_eq!(links::<Esa390>(), (0x8000_0202, 0x8000_0204));
}

#[test]
fn relative_instructions() {
    // LHI 2,-3; MHI 2,-2; TMLL 2,7; IPM 3; BRC 15,+4; (two skipped bytes) ; LGHI 4,-1
    let mut machine = Machine::<ZArch>::new();
    machine.run("A728 FFFD A72C FFFE A721 0007 B222 0030 A7F4 0003 0000 A749 FFFF");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.gr(2), 6);
    // The selected bits are 110: mixed, and the left one is one.
    assert_eq!(machine.gr(3) >> 28, 2);
    assert_eq!(machine.cpu.general_register(4), u64::MAX);
}

#[test]
fn sixty_four_bit_instructions() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x800, "8000 0000 0000 0000 FFFF FFFF 0000 0000");
    machine.cpu.set_general_register(5, u64::MAX);
    // LG 4,0x800; AGF 4,0x808; IPM 8; LR 5,4; LAY 6,-1; SLGFR 7,7; STG 4,0x810
    machine.run(
        "E340 0800 0004 E340 0808 0018 B222 0080 1854 E360 0FFF FF71 B91B 0077 E340 0810 0024",
    );
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.cpu.general_register(4), 0x7FFF_FFFF_FFFF_FFFF);
    assert_eq!(machine.gr(8) >> 28, 3);
    // A 32-bit load does not change the high half.
    assert_eq!(machine.cpu.general_register(5), u64::MAX);
    assert_eq!(machine.cpu.general_register(6), u64::MAX);
    assert_eq!(machine.read(0x810, 8), hex("7FFF FFFF FFFF FFFF"));
}

#[test]
fn operands_and_instructions_can_cross_a_page() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x0FFE, "1122 3344");
    machine.write_hex(0x1FFE, "E340 0005 0071");
    // LA 1,0xFFE; L 2,0(1); LA 3,0xFFF; BC 15,0xFFF(3) to LAY 4,5 at 0x1FFE
    machine.run("4110 0FFE 5820 1000 4130 0FFF 47F3 0FFF");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!((machine.gr(2), machine.gr(4)), (0x1122_3344, 5));
}
