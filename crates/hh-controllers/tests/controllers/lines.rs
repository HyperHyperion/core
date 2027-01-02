// SPDX-License-Identifier: QPL-1.0

//! Tests of the communication adapter 2703. The other end is a client of the test.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::{ConfigurationError, DeviceClass};

use crate::support::{Bench, End, GOOD, Step, control, ends, jump, read, write};

const WRITE: u8 = 0x01;
const READ: u8 = 0x02;
const PREPARE: u8 = 0x06;
const POLL: u8 = 0x09;
const SET_MODE: u8 = 0x23;
const ENABLE: u8 = 0x27;
const DIAL: u8 = 0x29;
const DISABLE: u8 = 0x2F;
/// The end of a command with an error.
const FAILED: End = ends(UnitStatus::FAILED);
/// The end of a command because of the halt function, or of the end of a transmission.
const EXCEPTION: UnitStatus = UnitStatus(0x0D);

/// Makes a machine with a line that answers calls.
///
/// - `arguments`: the other arguments.
fn answering(arguments: &[&str]) -> Bench {
    Bench::new("2703", &[&["lport=0", "lhost=127.0.0.1", "dial=in"], arguments].concat())
}

/// Returns the port in the description of the line.
///
/// - `bench`: the machine.
fn port(bench: &Bench) -> u16 {
    let text = bench.panel.describe();
    let mut words = text.split(' ').skip_while(|&word| word != "port");
    words.nth(1).unwrap().parse().unwrap()
}

/// Calls the line, while the program waits for the call.
///
/// - `bench`: the machine.
fn connect(bench: &Bench) -> TcpStream {
    bench.start(&[control(ENABLE)]);
    // The line rejects the call if the command did not start yet.
    while !bench.panel.describe().contains("connected") {
        let client = TcpStream::connect(("127.0.0.1", port(bench))).unwrap();
        // The line closes the connection, or it sends a greeting, or the program got the call.
        for _ in 0..1000 {
            if bench.panel.describe().contains("connected") {
                assert_eq!(bench.status(), GOOD);
                return client;
            }
            std::thread::yield_now();
        }
    }
    unreachable!("the line has a connection that the test did not make")
}

/// Reads an exact number of bytes.
///
/// - `client`: the client.
/// - `length`: the number of bytes.
fn receive(client: &mut TcpStream, length: usize) -> Vec<u8> {
    let mut data = vec![0; length];
    client.read_exact(&mut data).unwrap();
    data
}

/// Makes a command that waits for input. It has no data.
fn prepare() -> Step {
    read(PREPARE, 1).quiet()
}

#[test]
fn a_teletype_uses_the_line() {
    let bench = answering(&["lnctl=tele2", "uctrans=yes", "term=tty", "skip=88C9DF"]);
    assert_eq!(bench.panel.class(), DeviceClass::CommunicationLine);
    assert!(bench.panel.describe().starts_with("start-stop port"));
    assert_eq!(bench.run(&[read(READ, 10)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x80, 0x06]);
    let mut client = connect(&bench);
    assert_eq!(receive(&mut client, 28), b"Connected to the line 000C\r\n");
    // The program writes, waits for input and reads it. The additional characters do not arrive.
    bench.start(&[write(WRITE, &[0x12, 0x92, 0x88]), prepare(), read(READ, 100).quiet()]);
    assert_eq!(receive(&mut client, 2), b"HI");
    client.write_all(b"abc\r\n").unwrap();
    assert_eq!(bench.status(), End { residual: 95, ..GOOD });
    assert_eq!(bench.data(2, 5), [0x82, 0x42, 0xC3, 0xB1, 0x50]);
    // A short command does not get the full line.
    client.write_all(b"abc\r").unwrap();
    let end = bench.run(&[read(READ, 3)]);
    assert_eq!(end, End { channel: ChannelStatus::INCORRECT_LENGTH, ..GOOD });
    assert_eq!(bench.run(&[read(READ, 1)]), GOOD);
    assert_eq!(bench.data(0, 1), [0xB1]);
    // The operator interrupts the program.
    bench.start(&[read(READ, 10).quiet()]);
    client.write_all(&[0xFF, 0xF4]).unwrap();
    assert_eq!(bench.status().unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x40, 0]);
    assert_eq!(bench.run(&[control(DISABLE)]), GOOD);
    assert_eq!(client.read(&mut [0]).unwrap(), 0);
    assert!(bench.panel.describe().ends_with("disabled"));
}

#[test]
fn the_halt_function_ends_a_wait_with_a_status() {
    let bench = answering(&["lnctl=ibm1", "term=2741", "code=corr"]);
    bench.start(&[control(ENABLE)]);
    bench.halt();
    assert_eq!(bench.status().unit, EXCEPTION);
    let client = connect(&bench);
    bench.start(&[prepare(), read(READ, 10).quiet()]);
    bench.halt();
    assert_eq!(bench.status().unit, EXCEPTION);
    // The line is still connected.
    client.shutdown(Shutdown::Both).unwrap();
    assert_eq!(bench.run(&[prepare()]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x40, 0]);
}

#[test]
fn a_program_polls_a_synchronous_line() {
    let bench = answering(&[]);
    let mut client = connect(&bench);
    let list = [0xC1, 0xC1, 0x2D, 1, 0xC2, 0xC2, 0x2D, 2, 0xC3, 0x2D, 3];
    // The first station has no data, and the second one has. The program then reads.
    let steps = [
        write(SET_MODE, &[0x40]),
        write(POLL, &list).quiet(),
        jump(4),
        read(READ, 100).quiet(),
        control(0x03),
    ];
    bench.start(&steps);
    assert_eq!(receive(&mut client, 5), [0x32, 0x32, 0xC1, 0xC1, 0x2D]);
    client.write_all(&[0x32, 0x37]).unwrap();
    assert_eq!(receive(&mut client, 5), [0x32, 0x32, 0xC2, 0xC2, 0x2D]);
    client.write_all(&[0x02, 0xF1, 0x03]).unwrap();
    assert_eq!(bench.status(), End { residual: 1, ..GOOD });
    assert_eq!(bench.data(3, 5), [2, 0x02, 0xF1, 0x03, 0]);
    // After transparent text, the program can only write.
    assert_eq!(bench.run(&[write(WRITE, &[0x10, 0x02, 0x10])]), GOOD);
    assert_eq!(receive(&mut client, 4), [0x10, 0x02, 0x10, 0x10]);
    assert_eq!(bench.run(&[read(READ, 10).quiet()]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x80, 0]);
    assert_eq!(bench.run(&[write(WRITE, &[0x10, 0x03])]), GOOD);
    assert_eq!(bench.run(&[write(POLL, &[0xC1, 0xC1])]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x08, 0x84]);
}

#[test]
fn a_line_can_call() {
    let bench = Bench::new("2703", &["rto=1", "lport=5"]);
    assert_eq!(bench.run(&[control(ENABLE)]), FAILED);
    assert_eq!(bench.sense(2), [0x40, 0x2E]);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let number = format!("127=0=0=1={port}<").into_bytes();
    assert_eq!(bench.run(&[write(DIAL, &number), read(READ, 9).quiet()]).unit, FAILED.unit);
    assert_eq!(bench.sense(2), [0x01, 0xE3]);
    drop(listener.accept().unwrap());
    assert_eq!(bench.run(&[control(DISABLE)]), GOOD);
    drop(listener);
    assert_eq!(bench.run(&[write(DIAL, &number)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x40, 0]);
    assert!(bench.window.take()[0].contains("was not successful"));
}

#[test]
fn the_configuration_must_be_correct() {
    let error = |arguments: &[&str]| Bench::configure("2703", arguments).err().unwrap();
    for arguments in [
        &["lport=x"][..],
        &["dial=maybe"],
        &["term=3270"],
        &["code=ascii"],
        &["lnctl=sdlc"],
        &["skip=123"],
        &["eol=0D0A"],
        &["bs=smart"],
        &["other=1"],
        &["other"],
    ] {
        assert!(matches!(error(arguments), ConfigurationError::Argument { position: 1, .. }));
    }
    for arguments in [&["dial=in"][..], &["dial=no", "lport=0"], &["dial=no", "lport=0", "rport=1"]]
    {
        assert!(matches!(error(arguments), ConfigurationError::Missing(_)));
    }
    assert!(matches!(error(&["dial=no", "eto=5"]), ConfigurationError::Conflict(..)));
}
