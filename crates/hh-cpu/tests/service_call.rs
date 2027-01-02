// SPDX-License-Identifier: QPL-1.0

//! Tests of the instruction that requests a function of the service processor.

mod support;

use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::{Exit, Processor};
use support::{DONE, Machine, hex, wait_psw};

/// The address of the control block.
const BLOCK: u64 = 0x3000;
/// The wait state at the end of a program.
const WAIT: Exit = Exit::Wait { interruptible: false };

/// Makes a machine in which the registers request a description of the machine.
///
/// - `block`: the address of the control block.
/// - `header`: the first bytes of the block.
fn machine<A: Arch>(block: u64, header: &str) -> Machine<A> {
    let mut machine = Machine::<A>::new();
    machine.write(A::EXTERNAL.new, &wait_psw::<A>(DONE));
    machine.write_hex(BLOCK, header);
    machine.cpu.set_general_register(1, 0x0002_0001);
    machine.cpu.set_general_register(2, block);
    machine
}

/// Executes `SERVC`, and returns the condition code.
///
/// - `machine`: the CPU.
fn request<A: Arch>(machine: &mut Machine<A>) -> u8 {
    // SERVC 1,2; IPM 3
    machine.run("B220 0012 B222 0030");
    assert_eq!(machine.take_codes(), [1]);
    (machine.gr(3) >> 28) as u8
}

/// Tests that an interruption tells when the function is complete.
fn function_with_an_interruption<A: Arch>() {
    let mut machine = machine::<A>(BLOCK, "1000 00 000000 0000");
    assert_eq!(request(&mut machine), 0);
    // The response, and the size of the 64 KB of storage in units of 1 MB.
    assert_eq!(machine.read(BLOCK + 6, 2), hex("0010"));
    // The first function did not cause its interruption.
    assert_eq!(request(&mut machine), 2);
    machine.write_hex(0x310, "0000 0200");
    // LCTL 0,0,0x310; STOSM 0x800,1
    assert_eq!(machine.run("B700 0310 AD01 0800"), WAIT);
    assert_eq!(machine.take_codes(), []);
    assert_eq!(machine.read(0x86, 2), hex("2401"));
    assert_eq!(machine.read(0x80, 4), (BLOCK as u32).to_be_bytes());
    assert_eq!(request(&mut machine), 0);
}

#[test]
fn a_function_causes_an_interruption() {
    function_with_an_interruption::<Esa390>();
    function_with_an_interruption::<ZArch>();
}

#[test]
fn a_function_can_complete_immediately() {
    let mut machine = machine::<ZArch>(BLOCK, "1000 80 000000 0000");
    // A description of the machine always causes an interruption. Reading an event does not.
    machine.cpu.set_general_register(1, 0x0077_0005);
    assert_eq!(request(&mut machine), 1);
}

#[test]
fn an_incorrect_block_causes_a_program_interruption() {
    for (block, header, code) in [
        (BLOCK + 4, "", 6),
        (BLOCK, "0007", 6),
        // The block is in the prefix area.
        (0x1FF8, "", 6),
        (0x1_0000, "", 5),
        (0xFFF8, "", 5),
    ] {
        let mut machine = machine::<ZArch>(block, header);
        if block != BLOCK && block < 0x1_0000 {
            machine.write_hex(block, "0010");
        }
        machine.run("B220 0012");
        assert_eq!(machine.take_codes(), [code], "{block:X} {header}");
    }
    let mut machine = machine::<S370>(BLOCK, "1000");
    machine.run("B220 0012");
    assert_eq!(machine.take_codes(), [1]);
}
