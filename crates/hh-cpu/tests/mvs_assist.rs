// SPDX-License-Identifier: QPL-1.0

//! Tests of the MVS assists.

mod support;

use hh_cpu::features::AssistState;
use hh_cpu::format::Register;
use hh_cpu::{Arch, Cr0, Esa390, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, START};

/// The address of a word that contains the address of the control block.
const BLOCK_ADDRESS: u64 = 0x800;
/// The address of the CPU, the word that shows the locks, and the address of the lock
/// interface table.
const LOCKS: u64 = 0x810;
/// The address of the control block. The local lock is at the distance 0x80.
const BLOCK: u64 = 0x1000;
/// The address of the lock interface table.
const TABLE: u64 = 0x900;
/// The address of a CMS lock.
const CMS_LOCK: u64 = 0xA00;
/// The instructions, with the two addresses as operands.
const OBTAIN_LOCAL: &str = "E504 0800 0814";
const RELEASE_LOCAL: &str = "E505 0800 0814";
const OBTAIN_CMS: &str = "E506 0800 0814";
const RELEASE_CMS: &str = "E507 0800 0814";

/// Reads a word.
fn word<A: Arch>(machine: &Machine<A>, address: u64) -> u32 {
    u32::from_be_bytes(machine.read(address, 4).try_into().unwrap())
}

/// Makes a machine with the control blocks. Each routine of the control program is 16 bytes
/// after the one before, and starts at 0x2000.
fn machine<A: Arch>() -> Machine<A> {
    let mut machine = Machine::<A>::new();
    machine.write_hex(BLOCK_ADDRESS, "00001000");
    machine.write_hex(LOCKS, "00000041 00000000 00000900");
    machine.write_hex(TABLE - 16, "00002000 00002010 00002020 00002030");
    machine.cpu.set_register(Register::new(11), CMS_LOCK as u32);
    machine.cpu.set_register(Register::new(13), u32::MAX);
    machine
}

/// Runs one instruction.
///
/// - `is_done`: true if the instruction must do its work. If not, the value is the number of
///   the routine.
fn check<A: Arch>(machine: &mut Machine<A>, instruction: &str, wanted: Result<(), u32>) {
    machine.cpu.set_register(Register::new(12), 0_u32);
    machine.run(instruction);
    let result = [machine.gr(12), machine.gr(13)];
    match wanted {
        Ok(()) => assert_eq!(result, [0, 0], "{instruction}"),
        Err(routine) => {
            assert_eq!(result, [START as u32 + 6, 0x2000 + 16 * routine], "{instruction}");
        }
    }
    // The instruction after the instruction, or the routine, is not valid.
    assert_eq!(machine.take_codes(), [1]);
}

/// Obtains and releases the two locks in the correct and in the incorrect sequence.
fn locks_have_a_sequence<A: AssistState>() {
    let machine = &mut machine::<A>();
    // The program must have the local lock first.
    check(machine, OBTAIN_CMS, Err(2));
    check(machine, RELEASE_LOCAL, Err(1));
    check(machine, OBTAIN_LOCAL, Ok(()));
    assert_eq!((word(machine, BLOCK + 0x80), word(machine, LOCKS + 4)), (0x41, 1));
    check(machine, OBTAIN_LOCAL, Err(0));
    check(machine, OBTAIN_CMS, Ok(()));
    assert_eq!((word(machine, CMS_LOCK), word(machine, LOCKS + 4)), (BLOCK as u32, 3));
    check(machine, OBTAIN_CMS, Err(2));
    check(machine, RELEASE_LOCAL, Err(1));

    // Other work waits for the lock.
    machine.write_hex(CMS_LOCK + 4, "00000001");
    check(machine, RELEASE_CMS, Err(3));
    machine.write_hex(CMS_LOCK + 4, "00000000");
    check(machine, RELEASE_CMS, Ok(()));
    assert_eq!((word(machine, CMS_LOCK), word(machine, LOCKS + 4)), (0, 1));
    check(machine, RELEASE_LOCAL, Ok(()));
    assert_eq!((word(machine, BLOCK + 0x80), word(machine, LOCKS + 4)), (0, 0));
}

#[test]
fn a_program_obtains_the_locks_in_a_sequence() {
    locks_have_a_sequence::<S370>();
    locks_have_a_sequence::<Esa390>();
    locks_have_a_sequence::<ZArch>();
}

#[test]
fn a_lock_can_have_an_address_that_is_not_a_multiple_of_eight() {
    let machine = &mut machine::<S370>();
    machine.cpu.set_register(Register::new(11), CMS_LOCK as u32 + 4);
    check(machine, OBTAIN_LOCAL, Ok(()));
    check(machine, OBTAIN_CMS, Ok(()));
    machine.write_hex(CMS_LOCK + 8, "00000001");
    check(machine, RELEASE_CMS, Err(3));
    machine.write_hex(CMS_LOCK + 8, "00000000");
    check(machine, RELEASE_CMS, Ok(()));
    assert_eq!(word(machine, CMS_LOCK + 4), 0);
}

#[test]
fn operands_must_be_words_and_the_program_must_have_the_authority() {
    let mut machine = machine::<S370>();
    for instruction in ["E504 0801 0814", "E507 0800 0816", "E508 0800 0802", "E50D 0801 0800"] {
        machine.run(instruction);
        assert_eq!(machine.take_codes(), [6], "{instruction}");
    }
    // The trace instructions and the SVC assist do nothing.
    for instruction in ["E503 0801 0801", "E508 0800 0800", "E50A 0800 0800"] {
        machine.run(instruction);
        assert_eq!(machine.take_codes(), [1], "{instruction}");
    }
    // VM permits the instructions with control register 6.
    for (control, code) in [(0_u32, 2), (4, 1), (0x4000_0004, 2)] {
        machine.cpu.set_control_register(Register::new(6), control);
        machine.run_with(OBTAIN_LOCAL, |psw| psw[1] |= 1);
        assert_eq!(machine.take_codes(), [code], "{control:08X}");
    }
}

#[test]
fn the_control_program_fixes_a_page() {
    // The parameter list is at 0x900.
    let mut machine = machine::<S370>();
    machine.write_hex(TABLE + 0x34, "00003000");
    machine.run("E502 0000 0818");
    assert_eq!((machine.gr(14), machine.gr(15)), (START as u32 + 6, 0x3000));
}

#[test]
fn a_recovery_routine_goes_on_a_stack() {
    // The header is at 0xB00. The entries are at 0xE00, 0xE20 and so on, and there is an
    // extension table at 0xB78.
    let new = || {
        let mut machine = Machine::<S370>::new();
        machine.write_hex(0x380, "00000B00");
        machine.write_hex(0x3F4, "00003000");
        machine.write_hex(0x5C4, "AABBCCDD11223344");
        machine.write_hex(0xB00, "00000E00 00000E40 00000020 00000E00");
        machine.write(0xE20, &[0xFF; 0x60]);
        machine.cpu.set_register(Register::new(2), 0x0000_4560_u32);
        machine
    };
    // ADDFRR 1,2. The code, and the first two words of the entry.
    for (code, wanted) in
        [(0_u32, [0x4560, u32::MAX]), (0x83, [0x4561, 0xFFFF_FF83]), (0x08, [0x4561, 0xFFFF_FF48])]
    {
        let mut machine = new();
        machine.write_hex(0x49C, "40");
        machine.cpu.set_register(Register::new(1), code);
        machine.run("B242 0012");
        assert_eq!([word(&machine, 0xE20), word(&machine, 0xE24)], wanted, "{code:X}");
        assert_eq!(machine.read(0xE28, 0x20), [0; 0x20]);
        assert_eq!(machine.read(0xE48, 1), [0xFF]);
        assert_eq!((word(&machine, 0xB0C), machine.gr(1)), (0xE20, 0xE28));
        // The size of an extension entry is 8, for the two control registers.
        let authority = if code == 8 { 0xAABB_CCDD } else { 0 };
        assert_eq!(word(&machine, 0xB80), authority);

        machine.run("B242 0012");
        assert_eq!(word(&machine, 0xB0C), 0xE40);
        // The stack is full.
        machine.cpu.set_register(Register::new(1), 7_u32);
        machine.run("B242 0012");
        assert_eq!((word(&machine, 0xB0C), machine.gr(1)), (0xE40, 7));
    }
}

#[test]
fn a_program_exchanges_its_extended_authority() {
    let mut machine = Machine::<ZArch>::new();
    machine.cpu.set_control_register(Register::new(0), Cr0::ALL_FLOAT_REGISTERS);
    machine.cpu.set_control_register(Register::new(8), 0x1122_3344_5566_7788_u64);
    machine.cpu.set_register(Register::new(3), 0xAAAA_AAAA_BBBB_CCDD_u64);
    // ESEA 3
    machine.run("B99D 0030");
    assert_eq!(machine.cpu.general_register(3), 0xAAAA_AAAA_5566_CCDD);
    let control: u64 = machine.cpu.control_register(Register::new(8));
    assert_eq!(control, 0x1122_3344_CCDD_7788);
}
