// SPDX-License-Identifier: QPL-1.0

//! Tests of the trace table, and of the instructions for trap programs.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, S370, ZArch};
use support::spaces::*;
use support::tables::*;
use support::{Machine, hex};

/// The address of the trace table.
const TABLE: u64 = 0xF000;

/// The functions of the trace table. Each test uses one or more of them.
#[derive(Clone, Copy)]
struct Functions {
    branch: bool,
    mode: bool,
    space: bool,
    explicit: bool,
}

const NONE: Functions = Functions { branch: false, mode: false, space: false, explicit: false };
const BRANCH: Functions = Functions { branch: true, ..NONE };
const MODE: Functions = Functions { mode: true, ..NONE };
const SPACE: Functions = Functions { space: true, ..NONE };
const EXPLICIT: Functions = Functions { explicit: true, ..NONE };

/// Starts an empty trace table.
///
/// - `machine`: the machine.
/// - `address`: the address of the first entry.
/// - `functions`: the functions that are on.
fn start_trace<A: Arch>(machine: &mut Machine<A>, address: u64, functions: Functions) {
    let on = |is_on: bool, bits: u64| if is_on { bits } else { 0 };
    let value = address
        | on(functions.branch, A::TRACING.branch)
        | on(functions.mode, A::TRACING.mode)
        | on(functions.space, A::TRACING.space)
        | on(functions.explicit, A::TRACING.explicit);
    machine.write(TABLE, &[0; 0x200]);
    machine.cpu.set_control_register(Register::new(12), value);
}

/// Examines the contents of the trace table.
///
/// - `machine`: the machine.
/// - `expected`: the entries, as hexadecimal digits.
#[track_caller]
fn assert_trace<A: Arch>(machine: &Machine<A>, expected: &str) {
    let next: u64 = machine.cpu.control_register(Register::new(12));
    let length = (next & 0xFFC) as usize;
    assert_eq!(machine.read(TABLE, length), hex(expected));
}

/// Runs a program that has no exception, and examines the trace table.
///
/// - `machine`: the machine.
/// - `functions`: the functions that are on.
/// - `program`: the instructions, as hexadecimal digits.
/// - `expected`: the entries, as hexadecimal digits.
#[track_caller]
fn assert_traced<A: Arch>(
    machine: &mut Machine<A>,
    functions: Functions,
    program: &str,
    expected: &str,
) {
    start_trace(machine, TABLE, functions);
    assert_eq!(run(machine, 0, program), []);
    assert_trace(machine, expected);
}

/// Loads general registers.
fn set_registers<A: Arch>(machine: &mut Machine<A>, values: &[(u8, u64)]) {
    for &(register, value) in values {
        machine.cpu.set_register(Register::new(register), value);
    }
}

#[test]
fn each_branch_makes_an_entry() {
    let mut machine = machine::<Esa390>();
    set_registers(&mut machine, &[(5, 0x204), (6, 0x8000_0208), (7, 0x20A)]);
    // BALR 1,5; NOPR; at 204: BASR 1,0; BALR 1,6; at 208: BASSM 1,7; at 20A: BSM 0,6
    let program = "0515 0700 0D10 0516 0C17";
    assert_traced(&mut machine, BRANCH, program, "8000 0204 8000 0208 0000 020A");
    // The branch to the 64-bit mode has the address in two words.
    let mut machine = self::machine::<ZArch>();
    set_registers(&mut machine, &[(5, 0x204), (6, 0x8000_0000)]);
    start_trace(&mut machine, TABLE, BRANCH);
    // BASR 1,5; NOPR; at 204: BASR 1,6
    assert_eq!(run(&mut machine, 0, "0D15 0700 0D16"), [0x38]);
    assert_trace(&machine, "8000 0204 52C0 0000 0000 0000 8000 0000");
}

#[test]
fn an_architecture_without_the_table_ignores_the_controls() {
    let mut machine = machine::<S370>();
    set_registers(&mut machine, &[(5, 0x204)]);
    machine.cpu.set_control_register(Register::new(12), 0xFFFF_FFFF_u64);
    assert_eq!(run(&mut machine, 0, "0515 0700 1811"), []);
    assert_eq!(machine.cpu.control_register::<u32>(Register::new(12)), 0xFFFF_FFFF);
}

#[test]
fn a_change_of_the_address_mode_makes_an_entry() {
    let mut machine = machine::<ZArch>();
    set_registers(&mut machine, &[(5, 0x8000_0206), (6, 0x20D), (7, 0x8000_0214)]);
    // SAM31; SAM24; SAM64
    assert_traced(&mut machine, MODE, "010D 010C 010E", "5120 0000 0000 0202 5130 0000 0000 0206");
    // BASSM 1,5; NOPR; NOPR; at 206: BASSM 1,6; NOPR; NOPR; at 20C: BSM 0,7; NOPR; NOPR;
    // NOPR; at 214: SAM64
    let program = "0C15 0700 0700 0C16 0700 0700 0B07 0700 0700 0700 010E";
    let changes = "5120 0000 0000 0202 5130 0000 8000 0208 5120 0000 0000 020E \
                   5130 0000 8000 0216";
    assert_traced(&mut machine, MODE, program, changes);
    // One entry tells of the branch and of the change of the mode.
    let changes = "51A0 0000 8000 0206 51B0 0000 0000 020C 5120 0000 0000 020E \
                   5130 0000 8000 0216";
    assert_traced(&mut machine, Functions { branch: true, ..MODE }, program, changes);
    assert_traced(&mut machine, BRANCH, program, "8000 0206 8000 020C");
}

#[test]
fn trace_stores_registers() {
    let mut machine = machine::<ZArch>();
    machine.write_hex(DATA, "0123 4567 8123 4567");
    set_registers(&mut machine, &[(15, 0x1111_1111_2222_2222), (0, 0x3333_3333_4444_4444)]);
    start_trace(&mut machine, TABLE, EXPLICIT);
    // TRACE 15,0,0(9); TRACG 15,0,0(9); TRACE 15,0,4(9)
    assert_eq!(run(&mut machine, 0, "99F0 9000 EBF0 9000 000F 99F0 9004"), []);
    let entry = machine.read(TABLE, 52);
    assert_eq!(entry[..2], [0x71, 0]);
    assert_eq!(entry[8..20], hex("0123 4567 2222 2222 4444 4444"));
    assert_eq!(entry[20..22], [0x71, 0x80]);
    assert_eq!(entry[32..52], hex("0123 4567 1111 1111 2222 2222 3333 3333 4444 4444"));
    // The two entries contain different bits of the same clock.
    assert_eq!(entry[2..5], entry[24..27]);
    let next: u64 = machine.cpu.control_register(Register::new(12));
    assert_eq!(next, (TABLE + 52) | 1);

    // The instruction has no effect if the control bit is zero.
    assert_traced(&mut machine, NONE, "99F0 9000", "");
    assert_eq!(run(&mut machine, 0, "99F0 9002"), [6]);
}

#[test]
fn a_full_table_causes_an_exception() {
    let mut machine = machine::<ZArch>();
    set_registers(&mut machine, &[(1, 7), (5, 0x202)]);
    start_trace(&mut machine, TABLE + 0xFFC, BRANCH);
    // The exception nullifies the instruction.
    assert_eq!(run(&mut machine, 0, "0D15"), [0x16]);
    assert_eq!(machine.gr(1), 7);
    assert_eq!(machine.read(0x158, 8), hex("0000 0000 0000 0200"));
    // TRACE needs space for 16 registers.
    for (offset, codes) in [(0xFB0, vec![]), (0xFB4, vec![0x16])] {
        start_trace(&mut machine, TABLE + offset, EXPLICIT);
        assert_eq!(run(&mut machine, 0, "9911 9000"), codes);
    }
    // Low-address protection applies to the table.
    machine.cpu.set_control_register(Register::new(0), ZArch::CONTROL | 0x1000_0000);
    start_trace(&mut machine, 0x100, BRANCH);
    assert_eq!(run(&mut machine, 0, "0D15"), [4]);
}

#[test]
fn calls_between_address_spaces_make_entries() {
    let mut machine = spaces::<ZArch>();
    add_stack(&machine);
    set_entry(&machine, 1, 2, STACKING);
    machine.write_hex(CALLED, "0101");
    let all = Functions { branch: true, mode: true, ..SPACE };
    // PC 1
    let entries = "2200 0001 0000 0000 0000 0204 320A 0001 0000 0204 0000 0402";
    assert_traced(&mut machine, all, "B218 0001", entries);
    // SAM31; PC 1; SAM64. The call changes the address mode, and the return restores it.
    let entries = "5120 0000 0000 0202 2100 0001 8000 0206 5130 0000 8000 0206 \
                   3202 0001 8000 0206 0000 0402 5130 0000 8000 0208";
    assert_traced(&mut machine, all, "010D B218 0001 010E", entries);
    // LA 5,1; SSAR 5; SSAIR 5
    let program = "4150 0001 B225 0050 B99F 0050";
    assert_traced(&mut machine, all, program, "1000 0001 1001 0001");

    // SSAR 5; PT 3,6; at 20C: PTI 3,7
    set_registers(&mut machine, &[(5, 2), (3, 0xFFFF_0001), (6, 0x20C), (7, 0x210)]);
    let program = "B225 0050 B228 0036 0700 0700 B99E 0037";
    let entries = "1000 0002 3108 0001 0000 020C 3109 0001 0000 0210";
    assert_traced(&mut machine, all, program, entries);
}

#[test]
fn a_long_program_number_makes_a_different_entry() {
    let mut machine = spaces::<ZArch>();
    machine.cpu.set_control_register(Register::new(0), ZArch::CONTROL | 0x8_0000);
    // The linkage first table, and the linkage second table.
    write_words(&machine, LINKAGE_TABLE, &[0x4800]);
    write_words(&machine, 0x4800, &[ENTRY_TABLE as u32, 0]);
    set_entry(&machine, 1, 2, 0);
    machine.write_hex(CALLED, "B218 0004");
    set_registers(&mut machine, &[(5, 0x8_0000)]);
    start_trace(&mut machine, TABLE, Functions { mode: true, ..SPACE });
    // PC 1(5). The called program uses a number that is not valid.
    assert_eq!(run(&mut machine, 0, "B218 5001"), [0x23]);
    assert_trace(&machine, "220B 0000 0000 0204 0008 0001");
}

#[test]
fn a_branch_to_a_subspace_makes_an_entry() {
    let mut machine = spaces::<ZArch>();
    set_registers(&mut machine, &[(6, 0x204)]);
    // BSG 4,6
    assert_traced(&mut machine, SPACE, "B258 0046", "4200 0000 0000 0000 0000 0204");
    assert_traced(&mut machine, BRANCH, "B258 0046", "8000 0204");
    set_registers(&mut machine, &[(5, 0x8000_0000), (6, 0x208)]);
    // BSA 5,6; BC 15,20E; at 208: BSA 0,0
    let program = "B25A 0056 47F0 020E B25A 0000 0700";
    assert_traced(&mut machine, BRANCH, program, "8000 0208 8000 0204");
}

/// The trap control block, and the trap save area.
const BLOCK: u64 = 0xC100;
const AREA: u64 = 0xC200;

/// Replaces an instruction by a trap, and returns from the trap program.
///
/// - `options`: the first word of the trap control block.
/// - `parameters`: the parameter list of `RP`.
/// - `registers`: the offset in the save area of the registers 14 and 15.
fn a_trap_calls_a_program<A: Tables>(options: u32, parameters: &str, registers: [u64; 2]) {
    let mut machine = spaces::<A>();
    write_words(&machine, UNIT + 44, &[BLOCK as u32 | 1]);
    write_words(&machine, BLOCK, &[options, 0, 0, AREA as u32, 0, 0x8000_0400]);
    machine.write(AREA, &[0xEE; 0x100]);
    set_registers(&mut machine, &[(14, 0xE), (15, 0xC300)]);
    machine.cpu.set_access_register(Register::new(15), 0x55);
    // LR 2,15; LA 3,AREA(0); ICM 3,2,...; RP AREA-BLOCK(15)
    machine.write_hex(0x400, &format!("182F 4130 0007 B277 F100 {parameters}"));
    // TR2; LR 4,3; LR 5,15; TRAP4 123(15)
    assert_eq!(run(&mut machine, 0x10, "01FF 1843 185F B2FF F123 1863"), []);
    assert_eq!([2, 4, 5, 6].map(|r| machine.gr(r)), [BLOCK as u32, 7, 0xC300, 7]);
    assert_eq!(machine.cpu.access_register(Register::new(15)), 0x55);
    // The second trap wrote the flags, the operand address and the access register.
    assert_eq!(machine.read(AREA, 16), hex("4004 0000 0000 0000 0000 C423 0000 0055"));
    let psw = machine.read(AREA + 16, 16);
    assert_eq!(psw[2], 0x10);
    let address = if options & 0x4_0000 != 0 { 14 } else { 6 };
    assert_eq!(psw[address..address + 2], [2, 0x0A]);
    for (register, offset) in [(14, registers[0]), (15, registers[1])] {
        let value = [0xE, 0xC300][register - 14_usize];
        assert_eq!(machine.read(AREA + offset, 4), u32::to_be_bytes(value));
    }
    let end = if options & 0x2_0000 != 0 { 160 } else { 96 };
    assert_eq!(machine.read(AREA + end - 1, 2)[1], 0xEE);

    // The control program can turn the traps off.
    write_words(&machine, UNIT + 44, &[BLOCK as u32]);
    assert_eq!(run(&mut machine, 0, "01FF"), [0x13]);
}

#[test]
fn traps_call_a_program() {
    // The offsets of the PSW, of the access register and of the general register.
    a_trap_calls_a_program::<Esa390>(0, "0000 0010 000C 005C", [0x58, 0x5C]);
    let all = "0007 0010 000C 009C 0098";
    a_trap_calls_a_program::<ZArch>(0x6_0000, all, [0x94, 0x9C]);
    a_trap_calls_a_program::<ZArch>(0x4_0000, "0004 0010 000C 005C", [0x58, 0x5C]);
}

#[test]
fn resume_program_examines_the_new_state() {
    let mut machine = machine::<ZArch>();
    set_registers(&mut machine, &[(8, DATA + 0x100)]);
    machine.write_hex(DATA + 0x118, "0000 0007 0000 0009");
    // RP 0(8), and its parameter list: PSW at 0, registers at 18 and 1C.
    let program = "B277 8000 0000 0000 0018 001C";
    for (psw, codes) in [
        // A 24-bit address, a 64-bit address, and an address that is not even.
        ("0000 3F00 0000 0500", vec![]),
        ("0000 3F01 8000 0500", vec![]),
        ("0000 3F00 0000 0501", vec![6]),
        // The address is too large, and the address mode is not valid.
        ("0000 3F00 0100 0500", vec![6]),
        ("0000 3F01 0000 0500", vec![6]),
    ] {
        machine.write_hex(DATA + 0x100, psw);
        machine.write_hex(0x500, "B222 0010");
        set_registers(&mut machine, &[(8, DATA + 0x100), (1, 0)]);
        assert_eq!(run(&mut machine, 0, program), codes, "{psw}");
        if codes.is_empty() {
            assert_eq!([1, 8].map(|r| machine.gr(r)), [0x3F00_0000, 9]);
            assert_eq!(machine.cpu.access_register(Register::new(8)), 7);
        }
    }
    // A problem program cannot select the home space.
    machine.write_hex(DATA + 0x100, "0000 C001 8000 0500");
    set_registers(&mut machine, &[(8, DATA + 0x100)]);
    let exit = machine.run_with(program, |psw| {
        psw[0] |= 4;
        psw[1] |= 1;
    });
    assert_eq!((exit, machine.take_codes()), (WAIT, vec![2]));
    // The reserved bits of the parameter list must be zero.
    assert_eq!(run(&mut machine, 0, "B277 8000 0008 0000 0018 001C"), [6]);

    // The entry of the trace table tells of the branch and the address mode.
    let both = Functions { branch: true, ..MODE };
    for (functions, entry) in
        [(both, "51A0 0000 0000 0500"), (MODE, "5120 0000 0000 0204"), (BRANCH, "0000 0500")]
    {
        machine.write_hex(DATA + 0x100, "0000 0000 0000 0500");
        set_registers(&mut machine, &[(8, DATA + 0x100)]);
        assert_traced(&mut machine, functions, program, entry);
    }
}
