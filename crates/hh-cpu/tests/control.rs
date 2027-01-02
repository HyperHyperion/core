// SPDX-License-Identifier: QPL-1.0

//! Tests of the control instructions, the storage keys, the clock and the timers.

mod support;

use std::thread;
use std::time::{Duration, Instant};

use hh_cpu::{Arch, Esa390, FeatureSet, S370, ZArch};
use hh_processor::system::LoadDevice;
use hh_processor::{Clock, Event, Exit, Observer, Processor, code_page};
use hh_storage::{KeyBlock, StorageKey};
use support::{DONE, Machine, hex, running_psw, system, wait_psw};

/// The wait state at the end of a test program.
const WAIT: Exit = Exit::Wait { interruptible: false };
/// The operation exception that ends a test program.
const END: u16 = 1;

/// Runs a z/Architecture program in the problem state. The program starts at 0x400.
fn run_in_problem_state(machine: &mut Machine<ZArch>, program: &str) {
    machine.write_hex(0x300, "0001 0001 8000 0000 0000 0000 0000 0400");
    machine.write_hex(0x400, program);
    machine.run("B2B2 0300");
}

/// Makes a machine with an external new PSW that is a wait state.
fn machine_with_external_psw<A: Arch>() -> Machine<A> {
    let machine = Machine::<A>::new();
    machine.write(A::EXTERNAL.new, &wait_psw::<A>(DONE));
    machine
}

/// Runs the CPU until the program ends or ten seconds elapse.
fn run_to_end<A: Arch>(machine: &mut Machine<A>) -> Exit {
    let begin = Instant::now();
    loop {
        let exit = machine.cpu.run(10_000);
        if exit != Exit::Budget || begin.elapsed() > Duration::from_secs(10) {
            return exit;
        }
    }
}

#[test]
fn system_mask_changes() {
    let mut machine = Machine::<ZArch>::new();
    // STOSM 0x800,0x43; STNSM 0x801,0xBE
    machine.run("AD43 0800 ACBE 0801");
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!(machine.read(0x800, 2), hex("0043"));
    assert_eq!(machine.read(0x150, 1), hex("02"));
    // SSM with a valid mask, and then with a mask that is not valid.
    machine.write_hex(0x300, "0280");
    machine.run("8000 0300 8000 0301");
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x150, 1), hex("80"));
}

#[test]
fn control_register_0_can_prevent_ssm() {
    let mut machine = Machine::<Esa390>::new();
    machine.write_hex(0x300, "4000 0000 00");
    // LCTL 0,0,0x300; SSM 0x304
    machine.run("B700 0300 8000 0304");
    assert_eq!(machine.take_codes(), [0x13]);
}

#[test]
fn psw_key_changes() {
    let mut machine = Machine::<ZArch>::new();
    // SPKA 0x50; IPK
    machine.run("B20A 0050 B20B 0000");
    assert_eq!(machine.gr(2), 0x50);
    machine.take_codes();
    // In the problem state, control register 3 permits key 8 only.
    machine.write_hex(0x310, "0080 0000");
    run_in_problem_state(&mut machine, "B20A 0080 B20A 0090");
    assert_eq!(machine.take_codes(), [2]);
    machine.run("B733 0310");
    machine.take_codes();
    run_in_problem_state(&mut machine, "B20A 0080 B20A 0090");
    assert_eq!(machine.take_codes(), [2]);
    assert_eq!(machine.read(0x150, 16), hex("0081 0001 8000 0000 0000 0000 0000 0408"));
}

#[test]
fn control_instructions_are_privileged() {
    for instruction in [
        "0107",
        "B200 0800",
        "B201 0800",
        "B262 0012",
        "B280 0800",
        "B9AC 0012",
        "B9AE 0012",
        "EB00 0800 0071",
        "8000 0800",
        "AC00 0800",
        "AD00 0800",
        "B202 0800",
        "B204 0800",
        "B206 0800",
        "B207 0800",
        "B208 0800",
        "B209 0800",
        "B20B 0000",
        "B20D 0000",
        "B210 0800",
        "B211 0800",
        "B212 0800",
        "B229 0012",
        "B22A 0012",
        "B22B 0012",
        "B22C 0012",
        "B246 0012",
        "B24B 0012",
        "E501 0800 0000",
    ] {
        let mut machine = Machine::<ZArch>::new();
        run_in_problem_state(&mut machine, instruction);
        assert_eq!(machine.take_codes(), [2], "{instruction}");
    }
}

/// Sets the prefix to 0x5000 and stores it.
///
/// - `expected`: the prefix that the CPU must use.
fn set_and_store_prefix<A: Arch>(expected: u32) {
    let mut machine = Machine::<A>::new();
    // SPX 0x300; STPX 0x304
    let program = "B210 0300 B211 0304";
    machine.write_hex(0x300, "0000 5000");
    machine.write(u64::from(expected), &machine.read(0, 0x400));
    // After SPX, the CPU fetches the program from the new prefix area.
    machine.write_hex(u64::from(expected) + 0x200, program);
    assert_eq!(machine.run(program), WAIT);
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!(machine.read(u64::from(expected) + 0x304, 4), expected.to_be_bytes());
}

#[test]
fn prefix_has_the_size_of_the_prefix_area() {
    set_and_store_prefix::<S370>(0x5000);
    set_and_store_prefix::<Esa390>(0x5000);
    set_and_store_prefix::<ZArch>(0x4000);
}

#[test]
fn prefix_must_be_in_storage() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0010 0000");
    machine.run("B210 0300");
    assert_eq!(machine.take_codes(), [5]);
}

#[test]
fn cpu_identification() {
    let mut machine = Machine::<ZArch>::new();
    machine.cpu.connect(&system(), 3);
    // STIDP 0x800; STAP 0x808; STIDP 0x804
    machine.run("B202 0800 B212 0808 B202 0804");
    assert_eq!(machine.take_codes(), [6]);
    // The partition has the number 1.
    assert_eq!(machine.read(0x800, 8), hex("0031 0001 0586 0000"));
    assert_eq!(machine.read(0x808, 2), hex("0003"));
}

#[test]
fn test_block_writes_zeros() {
    let mut machine = Machine::<ZArch>::new();
    machine.write(0x2000, &[0xFF; 0x1001]);
    machine.write_hex(0x300, "0000 2ABC");
    // LA 0,5; L 1,0x300; TB 0,1; IPM 3
    machine.run("4100 0005 5810 0300 B22C 0001 B222 0030");
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!((machine.gr(0), machine.gr(3) >> 28), (0, 0));
    assert!(machine.read(0x2000, 0x1000).iter().all(|&byte| byte == 0));
    assert_eq!(machine.read(0x3000, 1), [0xFF]);
}

#[test]
fn test_protection_reports_the_permitted_accesses() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0000 2000 0000 3000");
    for (address, key) in [(0x2000, 0x28), (0x3000, 0x20)] {
        machine.storage.keys().set(address, KeyBlock::FourK, StorageKey::new(key));
    }
    // Load both addresses. After each TPROT, IPM saves the condition code.
    machine.run(
        "5810 0300 5820 0304 E501 1000 0010 B222 0030 E501 2000 0010 B222 0040
         E501 2000 0020 B222 0050",
    );
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!([3, 4, 5].map(|register| machine.gr(register) >> 28), [2, 1, 0]);
}

#[test]
fn storage_keys_of_4k_blocks() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0000 2000");
    // L 1,0x300; LA 2,0x36; SSKE 2,1; RRBE 0,1; IPM 3; ISKE 4,1
    machine.run("5810 0300 4120 0036 B22B 0021 B22A 0001 B222 0030 B229 0041");
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!((machine.gr(3) >> 28, machine.gr(4)), (3, 0x32));
}

#[test]
fn one_instruction_reads_64_reference_bits() {
    let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), 0x8_0000);
    for address in [0x4_0000, 0x4_3000, 0x7_F000] {
        machine.storage.keys().set(address, KeyBlock::FourK, StorageKey::new(0x36));
    }
    machine.write_hex(0x300, "0004 5678 0008 0000");
    // L 1,0x300; IRBM 2,1; RRBM 3,1; IRBM 4,1; L 1,0x304; IRBM 2,1
    machine.run("5810 0300 B9AC 0021 B9AE 0031 B9AC 0041 5810 0304 B9AC 0021");
    // The last address is not in main storage.
    assert_eq!(machine.take_codes(), [5]);
    let bits = 1 << 63 | 1 << 60 | 1;
    assert_eq!([2, 3, 4].map(|number| machine.cpu.general_register(number)), [bits, bits, 0]);
    // The instruction does not change the other bits of the key.
    let key = machine.storage.keys().get(0x4_3000, KeyBlock::FourK);
    assert_eq!(key, StorageKey::new(0x32));
}

#[test]
fn a_program_can_keep_the_breaking_event_address() {
    let mut machine = Machine::<ZArch>::new();
    machine.write_hex(0x300, "0000 0000 1234 5678");
    machine.write(0x310, &running_psw::<ZArch>(0x400));
    machine.write_hex(0x400, "B201 0808 B280 0300 B200 0304");
    // BRC 15,*+6; (2 bytes); STBEAR 0x800; LBEAR 0x300; LPSWEY 0x310
    machine.run("A7F4 0003 0000 B201 0800 B200 0300 EB00 0310 0071");
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x800, 16), hex("0000 0000 0000 0200 0000 0000 1234 5678"));
    // LPSWEY is not a breaking event. Thus the interruption shows the value of LBEAR.
    assert_eq!(machine.read(0x110, 8), hex("0000 0000 1234 5678"));
}

#[test]
fn storage_keys_of_2k_blocks() {
    let mut machine = Machine::<S370>::new();
    machine.write_hex(0x300, "0000 2800 0000 2000 0000 0000 0000 0400");
    // L 1,0x300; L 6,0x304; LA 2,0x36; SSK 2,1; ISK 4,1; RRB 0(1); ISK 5,1; ISK 7,6
    // Then load a BC-mode PSW.
    machine.run("5810 0300 5860 0304 4120 0036 0821 0941 B213 1000 0951 0976 8200 0308");
    assert_eq!(machine.take_codes(), [END]);
    assert_eq!([4, 5, 7].map(|register| machine.gr(register)), [0x36, 0x32, 0]);
    // In BC mode, ISK does not show the reference and change bits.
    machine.write_hex(0x400, "0981");
    machine.run("8200 0308");
    assert_eq!(machine.gr(8), 0x30);
    machine.take_codes();
    // The low four bits of the address must be zero.
    machine.run("4110 0004 0921");
    assert_eq!(machine.take_codes(), [6]);
}

#[test]
fn real_address_access() {
    let mut machine = Machine::<Esa390>::new();
    machine.write_hex(0x800, "1234 5678");
    // LA 1,0x800; LA 3,4(1); LURA 2,1; STURA 2,3; LA 3,2(1); LURA 2,3
    machine.run("4110 0800 4130 1004 B24B 0021 B246 0023 4130 1002 B24B 0023");
    assert_eq!(machine.take_codes(), [6]);
    assert_eq!(machine.read(0x804, 4), hex("1234 5678"));
}

#[test]
fn clock_values_increase() {
    let mut machine = Machine::<ZArch>::new();
    // STCK 0x800; STCKF 0x808; STCK 0x810; STCKE 0x817
    machine.run("B205 0800 B27C 0808 B205 0810 B278 0817");
    assert_eq!(machine.take_codes(), [END]);
    let clock = |address| {
        u64::from_be_bytes(machine.read(address, 8).try_into().expect("the length is eight"))
    };
    // The epoch index of STCKE is zero, and the clock starts at its second byte.
    let (first, second, extended) = (clock(0x800), clock(0x810), clock(0x818));
    assert_eq!(machine.read(0x817, 1), [0]);
    assert!(first < second && second < extended);
    let age = machine.cpu.clock().now() - first;
    assert!(Clock::duration(age) < Duration::from_secs(60));
}

#[test]
fn a_program_sets_the_clock() {
    let mut machine = Machine::<Esa390>::new();
    // SCK 0x300; STCK 0x800
    machine.run("B204 0300 B205 0800");
    assert_eq!(machine.take_codes(), [END]);
    // The clock started again from zero. One minute is less than 2 to the power 38.
    assert_eq!(machine.read(0x800, 3), [0; 3]);
}

/// Sets both timers to values that are in the past, and permits some interruptions.
///
/// - `control`: the value of control register 0.
/// - `code`: the external interruption code that must occur.
fn expired_timer(control: &str, code: &str) {
    let mut machine = machine_with_external_psw::<ZArch>();
    machine.write_hex(0x300, "0000 0000 0000 0000 FFFF FFFF FFFF 0000");
    machine.write_hex(0x310, control);
    // SCKC 0x300; SPT 0x308; LCTL 0,0,0x310; STOSM 0x800,1
    assert_eq!(machine.run("B206 0300 B208 0308 B700 0310 AD01 0800"), WAIT);
    assert_eq!(machine.take_codes(), []);
    assert_eq!(machine.read(0x86, 2), hex(code));
    assert_eq!(machine.read(0x130, 16), hex("0100 0001 8000 0000 0000 0000 0000 0210"));
}

#[test]
fn expired_timers_cause_external_interruptions() {
    expired_timer("0000 0800", "1004");
    expired_timer("0000 0400", "1005");
    // The clock comparator has the higher priority.
    expired_timer("0000 0C00", "1004");
}

#[test]
fn a_timer_ends_the_wait_state() {
    let mut machine = machine_with_external_psw::<ZArch>();
    let delay = Duration::from_millis(20);
    machine.write(0x300, &Clock::units(delay).to_be_bytes());
    machine.write_hex(0x308, "0000 0400");
    machine.write_hex(0x310, "0102 0001 8000 0000 0000 0000 0000 0400");
    // SPT 0x300; LCTL 0,0,0x308; LPSWE 0x310
    let exit = machine.run("B208 0300 B700 0308 B2B2 0310");
    assert_eq!(exit, Exit::Wait { interruptible: true });
    let time = machine.cpu.wait_time().expect("the CPU timer is permitted");
    assert!(time <= delay);
    thread::sleep(time);
    assert_eq!(machine.cpu.run(10), WAIT);
    assert_eq!(machine.read(0x86, 2), hex("1005"));
    // No timer can end a wait with all interruptions off.
    assert_eq!(machine.cpu.wait_time(), None);
}

#[test]
fn the_interval_timer_interrupts_a_loop() {
    let mut machine = machine_with_external_psw::<S370>();
    machine.write_hex(0x50, "0000 0005");
    machine.write_hex(0x300, "0108 0000 0000 0400");
    machine.write_hex(0x400, "47F0 0400");
    machine.run("8200 0300");
    assert_eq!(run_to_end(&mut machine), WAIT);
    assert_eq!(machine.read(0x86, 2), hex("0080"));
    assert_eq!(machine.read(0x18, 8), hex("0108 0000 0000 0400"));
    assert!(machine.read(0x50, 1)[0] & 0x80 != 0);
}

#[test]
fn a_program_does_not_see_a_timer_that_expired() {
    let mut machine = machine_with_external_psw::<ZArch>();
    // The CPU timer expires after one microsecond.
    machine.write_hex(0x300, "0000 0000 0000 1000 0000 0400");
    // LA 1,500; STOSM 0x800,1; LCTL 0,0,0x308; SPT 0x300; BCT 1,*; STPT 0x808
    machine.run("4110 01F4 AD01 0800 B700 0308 B208 0300 4610 0210 B209 0808");
    assert_eq!(machine.take_codes(), []);
    assert_eq!(machine.read(0x86, 2), hex("1005"));
    assert_eq!(machine.read(0x808, 8), [0; 8]);
}

/// Does the command `ECHO`, which returns its operand.
struct Operator;

impl Observer for Operator {
    fn event(&mut self, _event: Event) {}

    fn command(&mut self, command: &str) -> Option<String> {
        command.strip_prefix("ECHO ").map(str::to_owned)
    }
}

#[test]
fn a_program_reads_and_changes_the_device_of_the_program_load() {
    /// Runs `DIAG 2,4,308`. Returns the result in register 3.
    fn run(machine: &mut Machine<ZArch>, function: u32, area: u32) -> u32 {
        for (register, value) in [(2, area), (3, 0), (4, function)] {
            machine.cpu.set_general_register(register, value.into());
        }
        machine.run("8324 0308");
        machine.gr(3)
    }
    let mut machine = Machine::<ZArch>::new();
    let system = system();
    machine.cpu.connect(&system, 0);
    machine.write(0x1000, &[0xFF; 201]);
    assert_eq!(run(&mut machine, 6, 0x1000), 0x102);
    assert_eq!(machine.read(0x1000, 4), [0xFF; 4]);

    system.set_load_device(Some(LoadDevice { set: 1, number: 0x0A80 }));
    system.service.set_load_parameter("2");
    assert_eq!(run(&mut machine, 6, 0x1000), 1);
    assert_eq!(machine.read(0x1000, 24), hex("000000C800000000000000C002000000F240404040404040"));
    assert_eq!(machine.read(0x106C, 4), hex("00010A80"));
    assert_eq!(machine.read(0x10C7, 2), hex("00FF"));
    assert_eq!(machine.take_codes(), [END, END]);

    // The program selects a different device and parameter.
    machine.write_hex(0x1010, "F3C1");
    machine.write_hex(0x106D, "00 0190");
    assert_eq!(run(&mut machine, 5, 0x1000), 1);
    let device = LoadDevice { set: 0, number: 0x0190 };
    assert_eq!(system.load_device(), Some(device));
    assert_eq!(system.service.load_parameter().to_vec(), hex("F3C1404040404040"));
    // A different type of device.
    machine.write_hex(0x100C, "04");
    assert_eq!(run(&mut machine, 5, 0x1000), 0x102);
    assert_eq!(machine.take_codes(), [END, END]);

    // A function that does not exist, and an area that is not on a page boundary.
    for (function, area) in [(8, 0x1000), (6, 0x1008)] {
        run(&mut machine, function, area);
        assert_eq!(machine.take_codes(), [6], "{function}");
    }
}

#[test]
fn a_program_can_use_operator_commands() {
    /// Runs `DIAG 2,4,8`. Returns the registers 4 and 5, the condition code and the
    /// response area.
    fn examine<A: Arch>(length: u32, room: u32) -> (u32, u32, u8, Vec<u8>) {
        let mut machine = Machine::<A>::new();
        machine.cpu.observe(Box::new(Operator));
        machine.write(0x800, &code_page::to_guest("ECHO HELLO"));
        for (register, value) in [(2, 0x800), (3, 0x900), (4, length), (5, room)] {
            machine.cpu.set_general_register(register, value.into());
        }
        machine.run("8324 0008 B222 0060");
        let condition = (machine.gr(6) >> 28) as u8;
        (machine.gr(4), machine.gr(5), condition, machine.read(0x900, 6))
    }
    assert_eq!(examine::<S370>(0x4000_000A, 6), (0, 5, 0, hex("C8C5D3D3D600")));
    assert_eq!(examine::<Esa390>(0x4000_000A, 5), (0, 5, 0, hex("C8C5D3D3D600")));
    assert_eq!(examine::<ZArch>(0x4000_000A, 2), (0, 3, 1, hex("C8C500000000")));
    assert_eq!(examine::<ZArch>(0x0000_000A, 2), (0, 2, 0, vec![0; 6]));

    // A command that the machine does not permit, a function that does not exist, and a
    // reserved flag.
    for (program, length) in [("8324 0008", 4), ("8324 0FFF", 10), ("8324 0008", 0x0100_000A)] {
        let mut machine = Machine::<ZArch>::new();
        machine.cpu.set_general_register(2, 0x800);
        machine.cpu.set_general_register(4, length);
        machine.run(program);
        assert_eq!(machine.take_codes(), [6], "{program}");
    }
}
