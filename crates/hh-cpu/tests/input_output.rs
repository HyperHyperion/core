// SPDX-License-Identifier: QPL-1.0

//! Tests of the input/output instructions and interruptions, with a synthetic device.

mod support;

use hh_channel::{Outcome, UnitStatus};
use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::{Exit, Processor};
use support::device::RECORD;
use support::{Machine, hex, running_psw, wait_psw};

/// The device number in the tests.
const DEVICE: u16 = 0x0190;
/// The address of the program that gets control after an interruption.
const HANDLER: u64 = 0x300;
/// The end of a test program: a wait state with no interruptions.
const DONE: Exit = Exit::Wait { interruptible: false };
/// The address of the word with the name of the subchannel.
const NAME: u64 = 0x4F0;

/// Returns the instruction that waits for an interruption. It also stores its operand.
///
/// - `machine`: the machine.
fn wait_for_interruption<A: Arch>(machine: &Machine<A>) -> &'static str {
    let mut psw = wait_psw::<A>(0xBAD);
    psw[0] |= 2;
    machine.write(0x580, &psw);
    if A::PSW_SIZE == 16 { "B2B2 0580" } else { "8200 0580" }
}

/// Makes a machine with one device, and stores a program for the input/output interruption.
///
/// - `handler`: the program, as hexadecimal digits.
/// - `commands`: the channel program at address 600, in format 0.
fn machine<A: Arch>(handler: &str, commands: &str) -> Machine<A> {
    let machine = Machine::<A>::new();
    machine.write(A::INPUT_OUTPUT.new, &running_psw::<A>(HANDLER));
    machine.write_hex(HANDLER, handler);
    machine.write_hex(0x600, commands);
    machine
}

/// A program that enables the subchannel for class 3, and permits this class.
const ENABLE: &str = "5810 04F0 B232 0540 B766 04F4";
/// Reads a record to address 800, and quietly ignores the length.
const READ: &str = "0200 0800 2000 0050";
/// A command that waits until the program halts the device.
const WAIT: &str = "0A00 0800 2000 0050";

/// Makes a machine as [`machine`] does, with the control blocks for [`ENABLE`] and `SSCH 500`.
fn machine_with_subchannel<A: Arch>(handler: &str, commands: &str) -> Machine<A> {
    let machine = machine::<A>(handler, commands);
    machine.write_hex(NAME, "0001 0000 1000 0000");
    machine.write_hex(0x500, "CAFE 0001 0000 8000 0000 0600");
    machine.write_hex(0x540, "0000 0000 1880 0000 8000 0000 0000 FF00");
    machine
}

/// Runs a test that reads a record with an interruption at its end.
///
/// - `has_identification`: the CPU stores the interruption identification.
fn read_a_record<A: Arch>(has_identification: bool) {
    // TSCH 700; IPM 5; TSCH 700; IPM 6
    let mut machine = machine_with_subchannel::<A>("B235 0700 B222 0050 B235 0700 B222 0060", READ);
    let _device = machine.attach(0, DEVICE);
    // SSCH 500; IPM 4
    let wait = wait_for_interruption(&machine);
    let program = format!("{ENABLE} B233 0500 B222 0040 {wait}");
    assert_eq!(machine.run_with_waits(&program, |_| {}), DONE);
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!([4, 5, 6].map(|register| machine.gr(register) >> 28), [0, 0, 1]);
    assert_eq!(machine.read(0x800, 7), [RECORD, &[0]].concat());
    let identification = if has_identification { "1800 0000" } else { "0000 0000" };
    assert_eq!(machine.read(0xB8, 12), hex(&format!("0001 0000 CAFE 0001 {identification}")));
    // The second `TSCH` stored the same device status, but the status was not pending.
    assert_eq!(machine.read(0x704, 8), hex("0000 0608 0C00 004A"));
    assert_eq!(machine.read(0x703, 1), [0]);
    // The old PSW is the wait state.
    let old = machine.read(A::INPUT_OUTPUT.old, A::PSW_SIZE);
    assert_eq!(old[A::PSW_SIZE - 2..], [0x0B, 0xAD]);
}

#[test]
fn an_interruption_ends_a_wait() {
    read_a_record::<Esa390>(false);
    read_a_record::<ZArch>(true);
}

#[test]
fn a_cpu_that_runs_takes_an_interruption() {
    let mut machine = machine_with_subchannel::<ZArch>("B235 0700", READ);
    let _device = machine.attach(0, DEVICE);
    // SSCH 500; then a loop
    let exit = machine.run_with(&format!("{ENABLE} B233 0500 A7F4 0000"), |psw| psw[0] |= 2);
    let mut last = exit;
    while last == Exit::Budget {
        last = machine.cpu.run(1_000_000);
    }
    assert_eq!(last, DONE);
    assert_eq!(machine.read(0x800, 6), RECORD);
}

#[test]
fn the_program_can_accept_an_interruption_without_a_new_psw() {
    for address in ["0780", "0000"] {
        let mut machine = machine_with_subchannel::<ZArch>("", READ);
        let _device = machine.attach(0, DEVICE);
        // TPI; IPM 4; SSCH 500; TPI; BRC 8,*-4; IPM 5; SSCH 500; IPM 6
        let program = format!(
            "{ENABLE} B236 {address} B222 0040 B233 0500 B236 {address} A784 FFFE
             B222 0050 B233 0500 B222 0060"
        );
        machine.run(&program);
        assert_eq!(machine.take_codes(), [1]);
        // The program must test the subchannel before it can start the device again.
        assert_eq!([4, 5, 6].map(|register| machine.gr(register) >> 28), [0, 1, 1]);
        let at = if address == "0000" { 0xB8 } else { 0x780 };
        assert_eq!(machine.read(at, 8), hex("0001 0000 CAFE 0001"));
    }
}

#[test]
fn a_program_can_halt_and_clear_a_device() {
    const START: u8 = 0x40;
    for (function, requested) in [("B231", 0x20 | START), ("B230", 0x10)] {
        let mut machine = machine_with_subchannel::<Esa390>("B235 0700", WAIT);
        let _device = machine.attach(0, DEVICE);
        let wait = wait_for_interruption(&machine);
        // SSCH 500; HSCH or CSCH; IPM 4
        let program = format!("{ENABLE} B233 0500 {function} 0000 B222 0040 {wait}");
        assert_eq!(machine.run_with_waits(&program, |_| {}), DONE);
        assert_eq!(machine.gr(4) >> 28, 0);
        let status = machine.read(0x702, 2);
        assert_eq!((status[0] & 0xF0, status[1]), (requested, 1), "{function}");
    }
}

#[test]
fn the_channel_path_status_shows_a_program_that_runs() {
    let mut machine = machine_with_subchannel::<ZArch>("", WAIT);
    let _device = machine.attach(0, DEVICE);
    // SSCH 500; STCPS 7C0; TM 7C0,40; BRC 8,*-8
    machine.run(&format!("{ENABLE} B233 0500 B23A 07C0 9140 07C0 A784 FFFC"));
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0x7C0, 32), [[0x40].as_slice(), &[0; 31]].concat());
}

#[test]
fn the_information_block_contains_the_device_number() {
    let mut machine = machine_with_subchannel::<Esa390>("", "");
    let _device = machine.attach(0, DEVICE);
    machine.write(0x700, &[0xFF; 0x40]);
    // STSCH 700; IPM 4; LA 1,1(1); STSCH 700; IPM 5; SSCH 500; IPM 6
    machine.run(&format!(
        "{ENABLE} B234 0700 B222 0040 4111 0001 B234 0700 B222 0050 B233 0500 B222 0060"
    ));
    assert_eq!([4, 5, 6].map(|register| machine.gr(register) >> 28), [0, 3, 3]);
    let block = hex("0000 0000 1881 0190 8000 0080 0000 FF80 0100 0000 0000 0000 0000 0000");
    assert_eq!(machine.read(0x700, 28), block);
    assert_eq!(machine.read(0x700 + 40, 13), [[0; 12].as_slice(), &[0xFF]].concat());
}

#[test]
fn incorrect_operands_cause_an_exception() {
    // The instruction, the contents of general register 1, and the interruption code.
    for (instruction, name, code) in [
        ("B230 0000", "0000 0000", 0x15),
        ("B238 0000", "0009 0000", 0x15),
        ("B232 0542", "0001 0000", 6),
        ("B233 0502", "0001 0000", 6),
        ("B235 0702", "0001 0000", 6),
        ("B23A 0710", "0001 0000", 6),
        ("B236 0782", "0001 0000", 6),
        ("B237 0000", "0000 0001", 0x15),
        ("B237 0000", "0001 0000", 1),
        // A reserved bit of the path management control word is one.
        ("B232 0520", "0001 0000", 0x15),
        // The program requests a transport command.
        ("B233 0520", "0001 0000", 0x15),
        ("B276 0000", "0001 0000", 1),
    ] {
        let mut machine = machine_with_subchannel::<ZArch>("", READ);
        let _device = machine.attach(0, DEVICE);
        machine.write_hex(NAME, name);
        machine.write_hex(0x520, "0000 0000 0004 8000");
        machine.write_hex(0x520 + 26, "01");
        machine.run(&format!("5810 04F0 {instruction}"));
        assert_eq!(machine.take_codes(), [code], "{instruction}");
    }
    for opcode in ["B230", "B232", "B233", "B234", "B235", "B236", "B237", "B238", "B23A", "B276"] {
        let mut machine = machine_with_subchannel::<Esa390>("", READ);
        machine.run_with(&format!("{opcode} 0500"), |psw| psw[1] |= 1);
        assert_eq!(machine.take_codes(), [2], "{opcode}");
    }
}

/// Returns the condition code that `BALR 5,0` put in general register 5.
///
/// - `machine`: the machine.
fn condition(machine: &Machine<S370>) -> u32 {
    machine.gr(5) >> 28 & 3
}

#[test]
fn a_device_of_s370_has_a_number() {
    for (device, system_mask) in [(0x0190, 0x40), (0x0790, 0x02)] {
        let mut machine = machine::<S370>("0550", READ);
        let _device = machine.attach(0, device);
        machine.write_hex(0x48, "0000 0600");
        // SIO 190; then a wait state in BC mode
        let wait = wait_for_interruption(&machine);
        machine.write(0x580, &[system_mask, 2, 0, 0, 0, 0, 0x0B, 0xAD]);
        let exit = machine.run_with_waits(&format!("9C00 0{device:03X} {wait}"), |_| {});
        assert_eq!(exit, DONE);
        assert_eq!(machine.read(0x800, 6), RECORD);
        assert_eq!(machine.read(0x40, 8), hex("0000 0608 0C00 004A"));
        // The old PSW contains the device number.
        assert_eq!(machine.read(0x3A, 2), device.to_be_bytes());
        assert_eq!(machine.read(0xB8, 4), [0; 4]);
    }
}

#[test]
fn extended_control_stores_the_device_number_in_the_prefix_area() {
    let mut machine = machine::<S370>("", READ);
    let _device = machine.attach(0, DEVICE);
    machine.write_hex(0x48, "0000 0600");
    machine.write(0xB8, &[0xFF; 4]);
    let wait = wait_for_interruption(&machine);
    assert_eq!(machine.run_with_waits(&format!("9C01 0190 {wait}"), |_| {}), DONE);
    assert_eq!(machine.read(0xB8, 4), hex("FF00 0190"));
}

#[test]
fn a_program_of_s370_can_test_and_halt_a_device() {
    let mut machine = machine::<S370>("0550", WAIT);
    let device = machine.attach(0, DEVICE);
    machine.write_hex(0x48, "0000 0600");
    for (program, expected) in [
        ("9D00 0190 0550", 0),
        ("9D00 0191 0550", 3),
        ("9F00 0100 0550", 0),
        ("9F00 0200 0550", 3),
        ("9C00 0190 0550", 0),
        ("9D00 0190 0550", 2),
        ("9C00 0190 0550", 2),
        ("9E00 0190 0550", 1),
    ] {
        machine.run(program);
        assert_eq!(condition(&machine), expected, "{program}");
    }
    // TIO 190; BC 2,200: waits until the device stopped
    machine.run("9D00 0190 4720 0200 0550");
    assert_eq!(condition(&machine), 1);
    assert_eq!(machine.read(0x44, 2), [0, 0]);

    assert_eq!(device.line.present(UnitStatus::ATTENTION), Outcome::Accepted);
    machine.run("9F00 0100 0550");
    assert_eq!(condition(&machine), 1);
    // The pending status prevents the start of a channel program.
    machine.run("9C00 0190 0550");
    assert_eq!((condition(&machine), machine.read(0x44, 1)), (1, vec![0x80]));
}

#[test]
fn start_io_examines_the_first_command() {
    // The count of a data chain is zero. The second command is not permitted.
    for commands in ["0200 0800 8000 0000", "0000 0800 2000 0001", "02FF FFFF 2000 0001"] {
        let mut machine = machine::<S370>("", commands);
        let _device = machine.attach(0, DEVICE);
        machine.write_hex(0x48, "0000 0600");
        machine.run("9C00 0190 0550");
        assert_eq!(condition(&machine), 1);
        assert_eq!(machine.read(0x40, 6), hex("0000 0608 0020"));
        machine.run("9D00 0190 0550");
        assert_eq!(condition(&machine), 0);
    }
}

#[test]
fn the_type_of_a_channel_depends_on_its_number() {
    for (device, program, expected) in
        [(0x009, "B203 0000 0550", "1000 0000"), (0x190, "B203 0100 0550", "2000 0000")]
    {
        let mut machine = Machine::<S370>::new();
        let _device = machine.attach(0, device);
        machine.run(program);
        assert_eq!((condition(&machine), machine.read(0xA8, 4)), (0, hex(expected)));
        machine.run("B203 0200 0550");
        assert_eq!(condition(&machine), 3);
    }
}

#[test]
fn a_cpu_sees_only_the_devices_of_its_channel_set() {
    let mut machine = Machine::<S370>::new();
    let _device = machine.attach(1, DEVICE);
    for (program, expected) in [
        ("9D00 0190 0550", 3),
        ("B200 0001 0550", 0),
        ("9D00 0190 0550", 0),
        ("B200 0004 0550", 3),
        ("B201 0001 0550", 0),
        ("9D00 0190 0550", 3),
    ] {
        machine.run(program);
        assert_eq!(condition(&machine), expected, "{program}");
    }
}

#[test]
fn a_mask_keeps_an_interruption_pending() {
    let mut machine = machine_with_subchannel::<Esa390>("B235 0700 B222 0050", READ);
    let device = machine.attach(0, DEVICE);
    machine.run(ENABLE);
    device.line.present(UnitStatus::ATTENTION);
    // The program does not permit class 3.
    machine.cpu.set_control_register(Register::new(6), 0xEFFF_FFFF_u32);
    machine.run_with("1B55 0000", |psw| psw[0] |= 2);
    assert_eq!(machine.read(0xB8, 4), [0; 4]);
    machine.cpu.set_control_register(Register::new(6), u32::MAX);
    machine.run_with("1B55 0000", |psw| psw[0] |= 2);
    assert_eq!(machine.read(0xB8, 4), hex("0001 0000"));
    assert_eq!(machine.read(0x708, 1), [0x80]);
}

/// Tests that the program gets a machine-check interruption for a new device.
fn read_a_channel_report<A: Arch>() {
    // STCRW 700; IPM 5; STCRW 704; IPM 6
    let mut machine = Machine::<A>::new();
    machine.write(A::MACHINE_CHECK.new, &running_psw::<A>(HANDLER));
    machine.write_hex(HANDLER, "B239 0700 B222 0050 B239 0704 B222 0060");
    let _device = machine.attach(0, DEVICE);
    machine.write_hex(0x704, "FFFF FFFF");
    machine.write_hex(0x500, "1000 0000");
    let mut psw = wait_psw::<A>(0xBAD);
    psw[1] |= 4;
    machine.write(0x580, &psw);
    let wait = if A::PSW_SIZE == 16 { "B2B2 0580" } else { "8200 0580" };
    // LCTL 14,14,500; LA 7,123
    let program = format!("B7EE 0500 4170 0123 {wait}");
    assert_eq!(machine.run_with_waits(&program, |_| {}), DONE);
    assert_eq!(machine.read(0x700, 8), hex("0384 0000 0000 0000"));
    assert_eq!([5, 6].map(|register| machine.gr(register) >> 28), [0, 1]);
    // The channel report is pending, and the registers are correct.
    let code = machine.read(0xE8, 8);
    assert_eq!((code[1], code[3] & 0x1C), (0x40, 0x1C));
    let (area, size) = if A::PSW_SIZE == 16 { (0x1280, 8) } else { (0x180, 4) };
    assert_eq!(machine.read(area + 8 * size - 2, 2), hex("0123"));
    assert_eq!(machine.read(A::MACHINE_CHECK.old + A::PSW_SIZE as u64 - 2, 2), hex("0BAD"));
}

#[test]
fn a_new_device_causes_a_channel_report() {
    read_a_channel_report::<Esa390>();
    read_a_channel_report::<ZArch>();
}

#[test]
fn a_machine_check_saves_the_vector_registers() {
    let mut machine = Machine::<ZArch>::new();
    machine.write(ZArch::MACHINE_CHECK.new, &wait_psw::<ZArch>(0xD0));
    let _device = machine.attach(0, DEVICE);
    // The low bits of the address give the size of the area.
    machine.write_hex(0x11B0, "0000 0000 0000 2C0A");
    machine.write_hex(0x500, "1000 0000");
    machine.write_hex(0x508, "0006 0000");
    machine.write_hex(0x510, "0004 0001 8000 0000 0000 0000 0000 0300");
    // LCTL 14,14,500; LCTL 0,0,508; VGBM 31,5555; LPSWE 510
    let program = "B7EE 0500 B700 0508 E7F0 5555 0844 B2B2 0510";
    assert_eq!(machine.run(program), DONE);
    assert_eq!(machine.take_codes(), []);
    assert_eq!(machine.read(0x2C00 + 31 * 16, 4), hex("00FF 00FF"));
    // The code tells that the area is correct.
    assert_eq!(machine.read(0xEB, 1)[0] & 0x40, 0x40);
}

#[test]
fn the_reset_of_a_path_makes_a_channel_report() {
    let mut machine = Machine::<ZArch>::new();
    let _device = machine.attach(0, DEVICE);
    machine.cpu.set_general_register(1, 1);
    // STCRW 700; RCHP; IPM 4; STCRW 704
    machine.run("B239 0700 B23B 0000 B222 0040 B239 0704");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.gr(4) >> 28, 0);
    assert_eq!(machine.read(0x704, 4), hex("4482 0001"));
    machine.cpu.set_general_register(1, 0x100);
    machine.run("B23B 0000");
    assert_eq!(machine.take_codes(), [0x15]);
}

#[test]
fn the_monitor_counts_channel_programs() {
    let mut machine = machine_with_subchannel::<ZArch>("B235 0700", READ);
    let _device = machine.attach(0, DEVICE);
    // The subchannel uses block 2.
    machine.write_hex(0x540, "0000 0000 1890 0000 8000 0000 0002 FF00");
    machine.cpu.set_general_register(1, 2);
    machine.cpu.set_general_register(2, 0xA00);
    // SCHM
    let wait = wait_for_interruption(&machine);
    let program = format!("B23C 0000 {ENABLE} B233 0500 {wait}");
    assert_eq!(machine.run_with_waits(&program, |_| {}), DONE);
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.read(0xA40, 2), hex("0001"));
    for (options, origin) in [(4, 0), (2, 0xA10), (0x0100_0002, 0)] {
        machine.cpu.set_general_register(1, options);
        machine.cpu.set_general_register(2, origin);
        machine.run("B23C 0000");
        assert_eq!(machine.take_codes(), [0x15], "{options:X} {origin:X}");
    }
}
