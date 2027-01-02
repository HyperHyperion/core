// SPDX-License-Identifier: QPL-1.0

//! Tests of the controller 3705. Each test has a program, and a client that uses the Telnet
//! protocol.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use hh_channel::UnitStatus;
use hh_controllers::{ConfigurationError, DeviceClass};

use crate::support::{Bench, GOOD, control, ends, guest, read, write};

const WRITE: u8 = 0x01;
const READ: u8 = 0x02;
/// The end of a command that reads.
const END_OF_MESSAGE: UnitStatus = UnitStatus(0x0D);

/// Makes a message of the program that wants a response.
///
/// - `addresses`: the last byte of the receiver and of the sender. The subareas are 7 and 1.
/// - `properties`: the first byte of the properties.
/// - `request`: the request.
fn message(addresses: (u8, u8), properties: u8, request: &[u8]) -> Vec<u8> {
    let length = request.len() as u8 + 3;
    let header = [0x1C, 0, 0x38, addresses.0, 8, addresses.1, 0, 1, 0, length, properties, 0x80, 0];
    [&header, request].concat()
}

/// Waits until the controller asks for attention, and reads one message. The result starts with
/// the address of the sender, and then has the properties and the request.
///
/// - `bench`: the machine.
fn next(bench: &Bench) -> Vec<u8> {
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
    let end = bench.run(&[read(READ, 200).quiet()]);
    assert_eq!(end.unit, END_OF_MESSAGE);
    let data = bench.data(0, 200 - usize::from(end.residual));
    assert_eq!(data[..28], [&[28][..], &[0; 27]].concat());
    data[32..34].iter().chain(&data[38..]).copied().collect()
}

/// Reads from a client until some data arrive.
///
/// - `client`: the client.
/// - `end`: the data.
fn expect(client: &mut TcpStream, end: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    while !data.ends_with(end) {
        let mut byte = [0];
        client.read_exact(&mut byte).unwrap();
        data.push(byte[0]);
    }
    data
}

#[test]
fn a_typewriter_uses_the_controller() {
    let bench = Bench::new("3705", &["lport=0", "lhost=127.0.0.1", "ackspeed=1", "unitsz=100"]);
    assert_eq!(bench.panel.class(), DeviceClass::CommunicationLine);
    let text = bench.panel.describe();
    let port = text.split(' ').nth(1).unwrap().parse::<u16>().unwrap();
    assert_eq!(text, format!("port {port} reads 0 writes 0"));
    // There is no message before the program starts the controller.
    let end = bench.run(&[control(0x93), read(READ, 200).quiet()]);
    assert_eq!((end.unit, end.residual), (END_OF_MESSAGE, 200));
    let start = message((0, 0), 0x6B, &[0x11, 2, 0xD5]);
    assert_eq!(bench.run(&[write(WRITE, &start)]), GOOD);
    let name = [&[0x38, 0, 0xEB, 0x80, 0, 0x11, 2][..], &guest("MHP3705 ")].concat();
    assert_eq!(next(&bench), name);

    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    client.write_all(b"\xFF\xFB\x18\xFF\xFA\x18\x00VT100\xFF\xF0").unwrap();
    expect(&mut client, b"This terminal uses the controller 000C\r\n");
    let call = [0x38, 0, 0x0B, 0, 0, 1, 2, 0x84, 0x40, 1, 1, 0, 1, 0x70, 0, 0x17];
    assert_eq!(next(&bench), call);
    assert!(bench.panel.describe().contains("client 127.0.0.1 "));

    // The program starts the terminal, and then it shows a line.
    assert_eq!(bench.run(&[write(WRITE, &message((5, 0), 0x6B, &[0x0D, 1, 1]))]), GOOD);
    assert_eq!(next(&bench), [0x38, 5, 0xEB, 0x80, 0, 0x0D]);
    let line = message((5, 0), 3, &[&guest("HELLO")[..], &[0x0D, 0x25]].concat());
    assert_eq!(bench.run(&[write(WRITE, &line)]), GOOD);
    assert_eq!(next(&bench), [0x38, 5, 0x83, 0x80, 0]);
    assert!(expect(&mut client, b"HELLO\r\n").len() >= 7);
    client.write_all(b"HI\r\n").unwrap();
    assert_eq!(next(&bench), [&[0x38, 5, 3, 0x80, 0][..], &guest("HI")].concat());

    drop(client);
    assert_eq!(next(&bench), [0x38, 0, 0x0B, 0, 0, 1, 2, 0x81, 0, 0, 1]);
}

#[test]
fn the_controller_stops_when_the_program_does_not_read() {
    let bench = Bench::new("3705", &["lport=0", "ackspeed=1"]);
    bench.start(&[write(WRITE, &message((0, 0), 0x6B, &[0x11, 2]))]);
    assert_eq!(bench.status(), GOOD);
    for _ in 0..10 {
        assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
    }
    std::thread::sleep(Duration::from_millis(50));
    // After a command of the program, the controller asks again.
    assert_eq!(bench.run(&[control(0x31)]).unit, UnitStatus::COMPLETE);
    assert_eq!(next(&bench)[..2], [0x38, 0]);
}

#[test]
fn the_controller_rejects_unknown_commands() {
    let bench = Bench::new("3705", &["lport=0"]);
    assert_eq!(bench.run(&[write(0x05, &[1, 2, 3]), write(WRITE, &[1, 2, 3])]), GOOD);
    assert_eq!(bench.run(&[control(0x17)]).unit, UnitStatus(0x0E));
    assert_eq!(bench.sense(2), [0x80, 0]);
}

#[test]
fn incorrect_arguments_are_errors() {
    let missing = Bench::configure("3705", &["emu3791=yes"]).err();
    assert!(matches!(missing, Some(ConfigurationError::Missing(_))));
    let arguments = [
        "other=1",
        "lport",
        "lport=x",
        "unitsz=40",
        "locsuba=32",
        "rmtsuba=0",
        "locncpnm=LONGNAME9",
        "idblk=1000",
        "idnum=x",
        "emu3791=maybe",
    ];
    for argument in arguments {
        let error = Bench::configure("3705", &["lport=0", argument]).err();
        assert!(matches!(error, Some(ConfigurationError::Argument { .. })), "{argument}");
    }
    assert!(Bench::configure("3705", &["LPORT=0", "lhost=*", "dial=in", "switched=yes"]).is_ok());
}
