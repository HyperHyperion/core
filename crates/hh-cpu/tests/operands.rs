// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions for register pairs, decimal formats and long
//! operands.

mod support;

use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, hex};

/// Runs a program in ESA/390, and examines that it ends without an exception.
///
/// - `program`: the instructions, as hexadecimal digits.
/// - `data`: hexadecimal digits for address 0x800.
fn run(program: &str, data: &str) -> Machine<Esa390> {
    let mut machine = Machine::new();
    machine.write_hex(0x800, data);
    machine.run(program);
    assert_eq!(machine.take_codes(), [1]);
    machine
}

/// Runs a program in architecture `A`, and returns the first interruption code.
///
/// - `program`: the instructions, as hexadecimal digits.
/// - `data`: hexadecimal digits for address 0x800.
fn first_code<A: Arch>(program: &str, data: &str) -> u16 {
    let mut machine = Machine::<A>::new();
    machine.write_hex(0x800, data);
    machine.run(program);
    machine.take_codes()[0]
}

#[test]
fn multiply_and_divide() {
    // L 3,0x800; M 2,0x804; LR 4,2; LR 5,3; D 2,0x808
    let machine = run("5830 0800 5C20 0804 1842 1853 5D20 0808", "FFFF FFF9 1000 0000 7000 0001");
    assert_eq!((machine.gr(4), machine.gr(5)), (0xFFFF_FFFF, 0x9000_0000));
    // -0x7000_0000 divided by 0x7000_0001 is zero.
    assert_eq!((machine.gr(2), machine.gr(3)), (0x9000_0000, 0));

    let machine = run("9823 0800 5D20 0808", "FFFF FFFF FFFF FFF9 0000 0002");
    // The remainder has the sign of the dividend.
    assert_eq!((machine.gr(2), machine.gr(3)), (u32::MAX, -3i32 as u32));
}

#[test]
fn division_exceptions() {
    // LM 2,3,0x800; D 2,0x808. The quotient does not fit, or the divisor is zero.
    let program = "9823 0800 5D20 0808";
    for data in ["0000 0001 0000 0000 0000 0002", "0", "8000 0000 0000 0000 FFFF FFFF"] {
        let data = if data == "0" { "0000" } else { data };
        assert_eq!(first_code::<ZArch>(program, data), 9);
    }
    // An odd register, for MR, DR, SRDA, MVCL and CDS.
    for program in ["1C32", "1D32", "8E30 0001", "0E32", "BB23 0800"] {
        assert_eq!(first_code::<S370>(program, ""), 6, "{program}");
    }
}

#[test]
fn double_shifts() {
    // LM 2,3,0x800; SLDA 2,1; IPM 4; LM 6,7,0x800; SRDA 6,32; IPM 5
    let machine =
        run("9823 0800 8F20 0001 B222 0040 9867 0800 8E60 0020 B222 0050", "8000 0001 0000 0002");
    assert_eq!((machine.gr(2), machine.gr(3), machine.gr(4) >> 28), (0x8000_0002, 4, 3));
    assert_eq!((machine.gr(6), machine.gr(7), machine.gr(5) >> 28), (u32::MAX, 0x8000_0001, 1));
}

#[test]
fn decimal_conversion() {
    // CVB 1,0x800; CVD 1,0x810; PACK 0x818(3),0x808(5); UNPK 0x820(6),0x800(8)
    // MVO 0x828(3),0x808(2)
    let machine = run(
        "4F10 0800 4E10 0810 F224 0818 0808 F357 0820 0800 F121 0828 0808",
        "0000 0000 0012 345D F1F2 F3F4 C500 0000 0000 0000 0000 0000 0000 0000 0000 0000 \
         0000 0000 0000 0000 0000 0C",
    );
    assert_eq!(machine.gr(1) as i32, -12345);
    assert_eq!(machine.read(0x810, 8), hex("0000 0000 0012 345D"));
    assert_eq!(machine.read(0x818, 3), hex("12345C"));
    assert_eq!(machine.read(0x820, 6), hex("F0F1 F2F3 F4D5"));
    assert_eq!(machine.read(0x828, 3), hex("0F1F 2C"));

    // The data is not valid, or the number is too large.
    assert_eq!(first_code::<S370>("4F10 0800", "0000 0000 0000 00A0"), 7);
    assert_eq!(first_code::<S370>("4F10 0800", "0000 0214 7483 648C"), 9);
    assert_eq!(first_code::<S370>("4F10 0800", "0000 0214 7483 648D"), 1);
}

#[test]
fn packed_numbers_can_use_sixteen_bytes() {
    let mut machine = Machine::<ZArch>::new();
    machine.cpu.set_general_register(1, i64::MIN as u64);
    // CVDG 1,0x800; CVBG 2,0x800
    machine.run("E310 0800 002E E320 0800 000E");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0x800, 16), hex("0000 0000 0000 9223 3720 3685 4775 808D"));
    assert_eq!(machine.cpu.general_register(2), i64::MIN as u64);
}

#[test]
fn translation() {
    // TR 0x800(4),0x810; LA 1,0; TRT 0x804(3),0x810; IPM 3
    let machine = run(
        "DC03 0800 0810 4110 0000 DD02 0804 0810 B222 0030",
        "0003 0102 0000 0200 0000 0000 0000 0000 0000 AA00",
    );
    assert_eq!(machine.read(0x800, 4), hex("0000 00AA"));
    assert_eq!((machine.gr(1), machine.gr(2), machine.gr(3) >> 28), (0x806, 0xAA, 2));
}

#[test]
fn translation_uses_only_the_necessary_table_bytes() {
    // The machine has 64 kilobytes. Only four bytes of the table are in storage.
    // LA 5,0xFFF; A 5,0x804; TR 0x800(4),0(5); TRT 0x800(4),0(5)
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x800, "0003 0102 0000 EFFD");
    machine.write_hex(0xFFFC, "0000 0102");
    machine.run("4150 0FFF 5A50 0804 DC03 0800 5000 DD00 0800 5000");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0x800, 4), hex("0002 0001"));
}

#[test]
fn parts_of_bytes() {
    // MVN 0x800(2),0x804; MVZ 0x802(2),0x804; MVCIN 0x808(3),0x806
    // ICM 2,15,0x804; CLM 2,5,0x80C; IPM 3
    let machine = run(
        "D101 0800 0804 D301 0802 0804 E802 0808 0806 BF2F 0804 BD25 080C B222 0030",
        "AAAA AAAA 1234 5678 0000 0000 3479",
    );
    assert_eq!(machine.read(0x800, 4), hex("A2A4 1A3A"));
    assert_eq!(machine.read(0x808, 3), hex("5634 12"));
    assert_eq!(machine.gr(3) >> 28, 1);
}

#[test]
fn interlocked_updates() {
    // LM 2,5,0x800; CS 2,3,0x810; IPM 6; CS 2,3,0x810; IPM 7; CDS 2,4,0x810; IPM 8
    // TS 0x818; IPM 9; TS 0x818; IPM 10
    let machine = run(
        "9825 0800 BA23 0810 B222 0060 BA23 0810 B222 0070 BB24 0810 B222 0080 \
         9300 0818 B222 0090 9300 0818 B222 00A0",
        "0000 0001 0000 0002 0000 0003 0000 0004 0000 0001 0000 0002 7F00",
    );
    // The second CS loads the value 2. Thus CDS finds equal operands.
    assert_eq!(machine.gr(2), 2);
    let conditions = [6, 7, 8, 9, 10].map(|register| machine.gr(register) >> 28);
    assert_eq!(conditions, [0, 1, 0, 0, 1]);
    assert_eq!(machine.read(0x810, 9), hex("0000 0003 0000 0004 FF"));
    assert_eq!(first_code::<S370>("BA23 0802", ""), 6);
}

#[test]
fn index_loops() {
    // SR 1,1; SR 2,2; LA 4,2; LA 5,10; AR 2,1; BXLE 1,4,0x20C; then BRXH 1,4,+4
    let machine = run("1B11 1B22 4140 0002 4150 000A 1A21 8714 020C 8414 0004 0000 0000 1816", "");
    // The sum of 0, 2, 4, 6, 8 and 10.
    assert_eq!((machine.gr(1), machine.gr(2)), (0, 30));
}

#[test]
fn long_move_and_compare() {
    // LM 2,5,0x800; MVCL 2,4; IPM 6; LR 7,2; LR 8,5; LM 2,5,0x800; CLCL 2,4; IPM 9
    let program = "9825 0800 0E24 B222 0060 1872 1885 9825 0800 0F24 B222 0090";
    let mut machine = Machine::<Esa390>::new();
    // Move 0x1010 bytes and add 0x1FF0 padding bytes.
    machine.write_hex(0x800, "0000 3000 AA00 3000 0000 1800 4000 1010");
    machine.write(0x1800, &[7; 0x1010]);
    machine.run(program);
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0x400F, 2), [7, 0x40]);
    assert_eq!(machine.read(0x5FFF, 2), [0x40, 0]);
    assert_eq!((machine.gr(6) >> 28, machine.gr(7)), (2, 0x6000));
    // The length register keeps its padding byte.
    assert_eq!(machine.gr(8), 0x4000_0000);
    assert_eq!((machine.gr(2), machine.gr(3)), (0x6000, 0xAA00_0000));
    assert_eq!(machine.gr(9) >> 28, 0);
}

#[test]
fn destructive_overlap_moves_nothing() {
    let machine = run("9825 0800 0E24 B222 0060", "0000 0901 0000 0010 0000 0900 0000 0010 FF");
    assert_eq!(machine.gr(6) >> 28, 3);
    assert_eq!(machine.read(0x900, 2), [0, 0]);
}

#[test]
fn extended_lengths() {
    // LM 2,5,0x800; MVCLE 2,4,0x40; BRC 1,-4; IPM 6; LM 2,5,0x800; MVI 0x3000,0
    // CLCLE 2,4,0x40; BRC 1,-4; IPM 7
    let machine = run(
        "9825 0800 A824 0040 A714 FFFE B222 0060 9825 0800 4180 0FFF 9200 8801 \
         A924 0040 A714 FFFE B222 0070",
        "0000 1000 0000 3000 0000 4000 0000 0010",
    );
    assert_eq!(machine.read(0x1010, 1), [0x40]);
    assert_eq!(machine.read(0x3FFF, 1), [0x40]);
    assert_eq!(machine.gr(6) >> 28, 2);
    assert_eq!((machine.gr(2), machine.gr(7) >> 28), (0x1800, 1));
}

#[test]
fn strings() {
    // SR 0,0; LA 2,0x840; LA 3,0x800; MVST 2,3; IPM 6; LR 7,2; LA 4,0x900; LA 5,0x800
    // SRST 4,5; IPM 8; LA 2,0x840; LA 3,0x810; CLST 2,3; IPM 9
    let machine = run(
        "1B00 4120 0840 4130 0800 B255 0023 B222 0060 1872 4140 0900 4150 0800 B25E 0045 \
         B222 0080 4120 0840 4130 0810 B25D 0023 B222 0090",
        "C1C2 C300 0000 0000 0000 0000 0000 0000 C1C2 C3C4 00",
    );
    assert_eq!(machine.read(0x840, 5), hex("C1C2 C300 00"));
    assert_eq!((machine.gr(6) >> 28, machine.gr(7), machine.gr(3)), (1, 0x843, 0x813));
    assert_eq!((machine.gr(8) >> 28, machine.gr(4)), (1, 0x803));
    // The first string is the start of the second string. Thus it is low.
    assert_eq!((machine.gr(9) >> 28, machine.gr(2)), (1, 0x843));
    // Register 0 contains more than one byte.
    assert_eq!(first_code::<Esa390>("4100 0100 B255 0023", ""), 6);
}

#[test]
fn checksum_and_substrings() {
    // SR 1,1; LA 2,0x800; LA 3,9; CKSM 1,2; LR 9,1; LA 0,3; LA 1,0
    // LA 4,0x800; LA 5,8; LA 6,0x810; LA 7,8; CUSE 4,6; IPM 8
    let machine = run(
        "1B11 4120 0800 4130 0009 B241 0012 1891 4100 0003 4110 0000 4140 0800 4150 0008 \
         4160 0810 4170 0008 B257 0046 B222 0080",
        "FFFF FFFF 0000 0002 0100 0000 0000 0000 FF00 FFFF 0000 0003",
    );
    assert_eq!(machine.gr(9), 0x0100_0002);
    assert_eq!((machine.gr(2), machine.gr(3)), (0x809, 0));
    assert_eq!((machine.gr(4), machine.gr(5), machine.gr(6)), (0x802, 6, 0x812));
    assert_eq!(machine.gr(8) >> 28, 0);
}

#[test]
fn long_translation_stops_at_the_special_byte() {
    // LA 0,0x80; LA 2,0x800; LA 3,8; LA 4,0x900; TRE 2,4; IPM 5
    let mut machine = Machine::<Esa390>::new();
    machine.write_hex(0x800, "0102 0380 0102 0304");
    machine.write(0x900, &(0..=255).map(|byte| byte ^ 0xFF).collect::<Vec<u8>>());
    machine.run("4100 0080 4120 0800 4130 0008 4140 0900 B2A5 0024 B222 0050");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0x800, 5), hex("FEFD FC80 01"));
    assert_eq!((machine.gr(2), machine.gr(3), machine.gr(5) >> 28), (0x803, 5, 1));
}

#[test]
fn operands_that_overlap_change_one_byte_at_a_time() {
    /// An instruction for two operands of the same length, and its operation.
    type Case = (&'static str, fn(u8, u8) -> u8);
    let cases: [Case; 4] = [
        ("D2", |_, second| second),
        ("D6", |first, second| first | second),
        ("D7", |first, second| first ^ second),
        ("D1", |first, second| first & 0xF0 | second & 0x0F),
    ];
    let initial: Vec<u8> = (0..0x400u32).map(|number| (number * 37 % 251) as u8).collect();
    for (code, change) in cases {
        for length in [1, 2, 8, 33, 256] {
            // The second operand is at 0xF00. The first operand starts before it, at
            // the same address, in it, or after it. Both can go across a page.
            for first in [0xE80, 0xEFF, 0xF00, 0xF01, 0xF02, 0xF07, 0xF20, 0xFFF, 0x1000] {
                let mut machine = Machine::<ZArch>::new();
                machine.write(0xE00, &initial);
                machine.write_hex(0x300, &format!("0000 0F00 {first:08X}"));
                // LM 1,2,0x300; then the instruction with the operands 0(2) and 0(1).
                machine.run(&format!("9812 0300 {code}{:02X} 2000 1000", length - 1));

                let mut expected = initial.clone();
                for offset in 0..length {
                    let (target, source) = (first - 0xE00 + offset, 0x100 + offset);
                    expected[target] = change(expected[target], expected[source]);
                }
                assert_eq!(machine.read(0xE00, 0x400), expected, "{code} {length} {first:X}");
            }
        }
    }
}

#[test]
fn translate_can_change_its_own_table() {
    for (operand, table) in [(0x800usize, 0x900usize), (0x800, 0x840), (0x840, 0x800)] {
        let mut machine = Machine::<ZArch>::new();
        let mut expected: Vec<u8> = (0..0x200u32).map(|number| (number * 7 % 64) as u8).collect();
        machine.write(0x800, &expected);
        machine.run(&format!("DC7F 0{operand:X} 0{table:X}"));
        for offset in 0..0x80 {
            let byte = usize::from(expected[operand - 0x800 + offset]);
            expected[operand - 0x800 + offset] = expected[table - 0x800 + byte];
        }
        assert_eq!(machine.read(0x800, 0x200), expected, "{operand:X} {table:X}");
    }
}

#[test]
fn n3_instructions_operate_in_esa_390() {
    // LARL 1,*+6; LRV 2,0x800; RLL 3,2,8; EPSW 4,5
    let machine = run("C010 0000 0003 E320 0800 001E EB32 0008 001D B98D 0045", "0123 4567");
    assert_eq!(machine.gr(1), 0x206);
    assert_eq!((machine.gr(2), machine.gr(3)), (0x6745_2301, 0x4523_0167));
    assert_eq!((machine.gr(4), machine.gr(5)), (0x0008_0000, 0x8000_0216));
}
