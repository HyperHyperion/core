// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions for data queues, with a device that answers each signal.

mod support;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hh_channel::{
    ChannelPath, Command, ControlUnit, DeviceLine, QueueControl, Sense, Transfer, UnitStatus,
};
use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, ZArch};
use hh_processor::{Exit, Processor};
use support::{Machine, hex, running_psw};

/// The command that supplies the queues.
const ESTABLISH: u8 = 0x1B;
/// The command that activates the queues.
const ACTIVATE: u8 = 0x1F;
/// The page with the request and the response of `CHSC`.
const PAGE: u64 = 0x3000;
/// The state blocks of the input queue and of the output queue.
const STATES: u64 = 0x5000;

/// A device that causes an interruption for each signal.
struct Unit {
    sense: Sense,
    queues: Arc<QueueControl>,
}

impl ControlUnit for Unit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        code == ACTIVATE
    }

    fn channel_path(&self) -> ChannelPath {
        ChannelPath { kind: ChannelPath::NETWORK, identifier: Some(0x42), link_address: 0x0D20 }
    }

    fn queues(&self) -> Option<Arc<QueueControl>> {
        Some(Arc::clone(&self.queues))
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.code == ESTABLISH {
            data.establish_queues(&self.queues).unwrap();
        } else {
            let mut queues = data.activate_queues(&self.queues).unwrap();
            // The first wait has no signal.
            while queues.wait(Duration::from_secs(10)) {
                queues.interrupt();
            }
        }
        UnitStatus::COMPLETE
    }
}

/// Makes a machine with the device 0E20, and with control blocks that start it.
fn machine<A: Arch>() -> Machine<A> {
    let machine = Machine::<A>::new();
    let line = DeviceLine::default();
    let queues = Arc::new(QueueControl::new(1, 4));
    let control = Arc::clone(&queues);
    line.on_reset(move || control.call());
    let unit = Unit { sense: Sense::new(4), queues };
    machine.cpu.system().channels.attach(0, 0x0E20, &line, Box::new(unit)).unwrap();
    // The name of the subchannel, the classes, the request block and the channel program.
    machine.write_hex(0x4F0, "0001 0000 1000 0000");
    machine.write_hex(0x500, "CAFE 0001 0080 8000 0000 0600");
    machine.write_hex(0x600, "1B60 1000 0000 2000 1F20 0000 0000 0000");
    machine.write_hex(0x540, "0000 0000 1880 0000 8000 0000 0000 FF00");
    // One queue for each direction.
    machine.write_hex(0x2000, "0000 0000 0001 0001 0008 0008");
    machine.write_hex(0x2036, "4000");
    machine.write_hex(0x204E, "4800 0000 0000 0000 5000");
    machine.write_hex(0x206E, "4C00 0000 0000 0000 5080");
    machine
}

/// A program that enables the subchannel for class 3, and permits this class.
const ENABLE: &str = "5810 04F0 B232 0540 B766 04F4";

/// Does a request for the channel subsystem. It returns the code and the data of the response.
///
/// - `machine`: the machine.
/// - `request`: the request without its length, as hexadecimal digits.
fn call<A: Arch>(machine: &mut Machine<A>, request: &str) -> (u16, Vec<u8>) {
    let request = hex(request);
    let length = request.len() as u16 + 2;
    machine.write(PAGE, &[&length.to_be_bytes(), request.as_slice()].concat());
    // LHI 2,3; SLL 2,12; CHSC 2; IPM 4
    machine.run("A728 0003 8920 000C B25F 0020 B222 0040");
    assert_eq!(machine.take_codes(), [1]);
    assert_eq!(machine.gr(4) >> 28 & 15, 0);
    let header = machine.read(PAGE + u64::from(length), 8);
    let [size, code] = [0, 2].map(|at| u16::from_be_bytes([header[at], header[at + 1]]));
    assert_eq!(header[4..], [0; 4]);
    (code, machine.read(PAGE + u64::from(length) + 8, usize::from(size) - 8))
}

#[test]
fn the_channel_subsystem_describes_the_configuration() {
    let mut machine = machine::<ZArch>();
    let _device = machine.attach(0, 0x0190);
    // The channel paths 41 to 43 in the short format, and 01 and 42 in the long format.
    let (code, data) = call(&mut machine, "0002 0000 0041 0000 0043 0000 0000");
    assert_eq!(
        (code, data),
        (1, hex("0000 0041 0000 0000 8000 1142 0000 0000 0000 0043 0000 0000"))
    );
    let (code, data) = call(&mut machine, "0002 1000 0001 0000 0001 0000 0000");
    assert_eq!((code, data), (1, [hex("8000 1F01"), vec![0; 28]].concat()));
    assert_eq!(call(&mut machine, "0002 0000 0002 0000 0001 0000 0000").0, 3);

    // The subchannels 0 to 2 and their control units.
    let (code, data) = call(&mut machine, "0004 0000 0000 0000 0002 0000 0000");
    let expected = hex("C020 0E20 8080 0000 4200 0000 0000 0000 0D20");
    assert_eq!((code, data.len()), (1, 0x60));
    assert_eq!(data[..expected.len()], expected);
    assert_eq!(data[0x20..0x29], hex("C090 0190 8000 0001 01"));
    assert_eq!(data[0x40..], [0; 0x20]);
    let (code, data) = call(&mut machine, "0006 0000 0000 0000 0000 0000 0000");
    assert_eq!(
        (code, &data[..0x12]),
        (1, &hex("C080 0E20 0000 0000 4200 0000 0000 0000 0242")[..])
    );

    // The name of the partition is after the names of the partitions with lower numbers.
    let (code, data) = call(&mut machine, "0012 0000 0000 0000 0000 0000 0000");
    let number = usize::from(data[3]);
    assert_eq!((code, data.len(), data[2]), (1, 0x130, 1));
    assert_eq!(data[0xAC..0xAE], (0x8000_u16 >> (number - 1)).to_be_bytes());
    assert_ne!(data[0xB0 + 8 * number], 0);

    assert_eq!(call(&mut machine, "0001 0000 0000 0000 0000 0000 0000"), (2, vec![]));
}

#[test]
fn the_functions_depend_on_the_features() {
    /// Returns the numbers of the bits that are one.
    ///
    /// - `bytes`: the bytes.
    fn bits(bytes: &[u8]) -> Vec<usize> {
        (0..8 * bytes.len()).filter(|bit| bytes[bit / 8] & 0x80 >> (bit % 8) != 0).collect()
    }
    let functions = "0010 0000 0000 0000 0000 0000 0000";
    let queues = "0024 0000 0000 0000 0000 0000 0000";
    let mut machine_z = machine::<ZArch>();
    let (code, data) = call(&mut machine_z, functions);
    assert_eq!((code, data.len()), (1, 0xFE8));
    assert_eq!(bits(&data[..0x7F8]), [6, 7, 10, 12, 13, 41, 58, 61, 66, 67]);
    assert_eq!(bits(&data[0x7F8..]), [1, 2, 3, 8, 107]);
    let (_, data) = call(&mut machine_z, queues);
    assert_eq!(data[..0x18], hex("C000 0000 0000 EF00 0001 0004 0000 6000 0000 0000 FFFE FFFF"));

    let mut machine_390 = machine::<Esa390>();
    let (_, data) = call(&mut machine_390, functions);
    assert_eq!(bits(&data[..0x7F8]), [6, 7, 10, 12, 13, 41, 61]);
    let (_, data) = call(&mut machine_390, queues);
    assert_eq!(data[..0x18], hex("C000 0000 0000 E400 0001 0004 0000 6000 0000 0000 0000 0000"));
    assert_eq!(call(&mut machine_390, "0021 0000 0000 0000 0000 0000 0000").0, 2);
}

#[test]
fn an_incorrect_operand_is_an_exception() {
    let mut machine = machine::<ZArch>();
    // The page boundary, the shortest request and the longest request.
    for (address, length, code) in
        [("3010", 0x10_u16, 6), ("3000", 0x0F, 0x15), ("3000", 0x0FF9, 0x15)]
    {
        machine.write(0x3000, &length.to_be_bytes());
        machine.write(0x3010, &length.to_be_bytes());
        // LLILL 2,address; CHSC 2
        machine.run(&format!("A52F {address} B25F 0020"));
        assert_eq!(machine.take_codes(), [code], "{address} {length:X}");
    }
}

/// Runs a program until the queues of the device are active.
///
/// - `machine`: the machine.
fn activate(machine: &mut Machine<ZArch>) {
    // SSCH 500; IPM 4
    machine.run(&format!("{ENABLE} B233 0500 B222 0040"));
    assert_eq!((machine.take_codes(), machine.gr(4) >> 28 & 15), (vec![1], 0));
    let queues = machine.cpu.system().channels.find_device(0, 0x0E20).unwrap().queues().unwrap();
    let limit = Instant::now() + Duration::from_secs(20);
    while !queues.is_active() {
        assert!(Instant::now() < limit, "the queues are not active");
        thread::yield_now();
    }
}

#[test]
fn a_program_signals_the_device() {
    let mut machine = machine::<ZArch>();
    // The program did not enable the subchannel. Then, the queues are not active.
    machine.run("5810 04F0 A708 0001 B274 0000 B222 0040 B232 0540 B274 0000 B222 0050");
    assert_eq!([4, 5].map(|register| machine.gr(register) >> 28 & 15), [3, 1]);
    machine.take_codes();
    activate(&mut machine);
    // SIGA with each function, and with the token.
    for (register, function, code) in [
        ("5810 04F0", "0000", 0),
        ("5810 04F0", "0001", 0),
        ("5810 04F0", "0002", 0),
        ("5810 04F0", "0003", 0),
        ("5810 04F0", "0004", 1),
        ("C019 FFFE FFFF", "0081", 0),
        ("C019 FFFE FFFE", "0081", 3),
    ] {
        machine.run(&format!("A7F8 000F A708 {function} {register} B274 0000 B222 00F0"));
        let codes = machine.take_codes();
        if code == 1 {
            assert_eq!(codes, [6]);
        } else {
            assert_eq!((codes, machine.gr(15) >> 28 & 15), (vec![1], code), "{function}");
        }
    }
}

#[test]
fn a_thin_interruption_has_indicators() {
    let mut machine = machine::<ZArch>();
    machine.write(ZArch::INPUT_OUTPUT.new, &running_psw::<ZArch>(0x300));
    // The indicators are at 7000 and 7008, and the class is 3.
    let request = "0021 0000 0000 0000 0000 0000 0000 0000 0000 0000 7000 0000 0000 0000 7008
                   0000 0003 0000 0000 0000 0000 0001 0000";
    assert_eq!(call(&mut machine, request), (1, vec![]));
    // The operation code and the subchannel must be correct.
    assert_eq!(call(&mut machine, &request.replace("0021 0000", "0021 0001")).0, 3);
    assert_eq!(call(&mut machine, &request.replace("0001 0000", "0001 0009")).0, 3);
    activate(&mut machine);
    // LHI 0,0; L 1,4F0; SIGA; a loop
    let mut exit = machine.run_with("A708 0000 5810 04F0 B274 0000 A7F4 0000", |psw| psw[0] |= 2);
    while exit == Exit::Budget {
        exit = machine.cpu.run(1_000_000);
    }
    assert_eq!(machine.read(0xB8, 12), hex("0001 0000 CAFE 0001 9800 0000"));
    assert_eq!(machine.read(0x7000, 9), hex("0100 0000 0000 0000 01"));
}

/// Returns all 64 bits of a general register.
///
/// - `machine`: the machine.
/// - `register`: the number of the register.
fn wide(machine: &Machine<ZArch>, register: u8) -> u64 {
    machine.cpu.register(Register::new(register))
}

#[test]
fn a_program_changes_many_states() {
    let mut machine = machine::<ZArch>();
    // EQBS 2,4,6 with no active subchannel
    machine.run("C019 FFFE FFFF B99C 6024 B222 00F0");
    assert_eq!((machine.gr(15) >> 28 & 15, wide(&machine, 6) >> 32), (2, 3));
    machine.take_codes();
    activate(&mut machine);
    // The output queue has three completed buffers from position 126.
    machine.write(STATES + 0x80 + 126, &[0xA1; 2]);
    machine.write(STATES + 0x80, &[0xA1, 0x62]);
    // IIHF 2,1 (the queue); IILF 2,126; LHI 6,9; EQBS; IPM
    let position = "C019 FFFE FFFF C028 0000 0001 C029 0000 007E";
    machine.run(&format!("{position} A768 0009 B99C 6024 B222 00F0"));
    assert_eq!((wide(&machine, 2), wide(&machine, 6)), (1 << 32 | 1, 6));
    assert_eq!((machine.gr(4) & 0xFF, machine.gr(15) >> 28 & 15), (0xA1, 1));
    // SQBS 2,6,0xA0; the last buffer belongs to the device.
    machine.run(&format!("{position} A768 0009 EB26 00A0 008A B222 00F0"));
    assert_eq!((wide(&machine, 2), wide(&machine, 6)), (1 << 32 | 1, 32 << 32 | 6));
    assert_eq!(machine.read(STATES + 0x80 + 126, 2), [0xA0; 2]);
    machine.run(&format!("{position} A768 0002 EB26 00A1 008A B222 00F0"));
    assert_eq!((machine.gr(6), machine.gr(15) >> 28 & 15), (0, 0));
    machine.take_codes();
    // The queue and the buffer must exist.
    for position in ["C028 0000 0002 C029 0000 0000", "C028 0000 0000 C029 0000 0080"] {
        machine.run(&format!("C019 FFFE FFFF {position} B99C 6024"));
        assert_eq!(machine.take_codes(), [6]);
    }
}

#[test]
fn a_program_clears_the_vector_summary() {
    let mut machine = machine::<ZArch>();
    // LHI 1,3; LGHI 5,-1; SVS 4
    machine.run("A718 0003 A759 FFFF B265 0040");
    assert_eq!((machine.gr(5), machine.take_codes()), (0, vec![1]));
    machine.run("A718 0002 B265 0040");
    machine.run("A718 0003 B265 0050");
    assert_eq!(machine.take_codes(), [6, 6]);
}
