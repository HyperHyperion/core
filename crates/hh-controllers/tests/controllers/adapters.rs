// SPDX-License-Identifier: QPL-1.0

//! Tests of the channel-to-channel adapters.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use hh_channel::UnitStatus;
use hh_controllers::{ConfigurationError, DeviceClass};

use crate::support::{Bench, End, GOOD, control, ends, read, write};

/// The command that selects the extended mode.
const EXTENDED: u8 = 0xC3;
/// The command that selects the basic mode.
const BASIC: u8 = 0x43;

/// Makes an adapter that is connected to the test.
///
/// - `mtu`: the largest number of bytes in a packet.
fn connected(mtu: &str) -> (Bench, TcpStream) {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = other.local_addr().unwrap().port().to_string();
    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let bench = Bench::new("3088", &["ctct", &free, "127.0.0.1", &remote, mtu]);
    let (stream, address) = other.accept().unwrap();
    assert_eq!(address.port().to_string(), free);
    (bench, stream)
}

#[test]
fn packets_go_in_both_directions() {
    let (bench, mut other) = connected("100");
    let block = [0, 19, 0, 9, 8, 0, 0, 0, b'o', b'n', b'e', 0, 8, 8, 0, 0, 0, b'2', b'3', 0, 0];
    assert_eq!(bench.run(&[control(EXTENDED), write(0x01, &block)]), GOOD);
    let mut packets = [0; 5];
    other.read_exact(&mut packets).unwrap();
    assert_eq!(&packets, b"one23");

    bench.start(&[read(0x02, 200).quiet()]);
    other.write_all(b"answer").unwrap();
    assert_eq!(bench.status(), End { residual: 184, ..GOOD });
    assert_eq!(
        bench.data(0, 16),
        [&[0, 14, 0, 12, 8, 0, 0, 0], b"answer".as_slice(), &[0; 2]].concat()
    );
}

#[test]
fn the_program_can_end_a_read_command() {
    let (bench, _other) = connected("1500");
    bench.start(&[read(0x02, 200)]);
    bench.halt();
    assert_eq!(bench.status().unit, UnitStatus(0));
}

#[test]
fn an_incorrect_block_is_an_error() {
    let (bench, _other) = connected("1500");
    assert_eq!(
        bench.run(&[control(EXTENDED), write(0x01, &[0, 9, 0, 5, 8])]).unit,
        UnitStatus::FAILED
    );
    assert_eq!(bench.sense(1), [0x08]);
    assert!(bench.window.take()[0].contains("position 2"));
    // Some operating systems send a block without packets, or a message.
    assert_eq!(bench.run(&[write(0x01, &[0, 0, 1])]), GOOD);
    let mut message = [0x40; 40];
    message[..6].copy_from_slice(&[0, 40, 0, 38, 0xC9, 0xE5]);
    assert_eq!(bench.run(&[write(0x01, &message)]), GOOD);
    assert_eq!(bench.window.take(), ["the program sent \"IV\" 40404040"]);
}

#[test]
fn the_modes_have_different_commands() {
    let (bench, _other) = connected("1500");
    assert_eq!(bench.run(&[read(0x04, 1)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.run(&[control(BASIC)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.run(&[control(EXTENDED), control(BASIC), control(EXTENDED)]), GOOD);
    assert_eq!(bench.run(&[read(0xE4, 7)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x30, 0x88, 0x08, 0x30, 0x88, 0x01]);
    assert_eq!(bench.run(&[read(0x24, 1)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x80]);
}

#[test]
fn an_adapter_without_connection_needs_the_operator() {
    let bench = Bench::new("CTCT", &["37991", "127.0.0.1", "37992", "1500"]);
    assert_eq!(bench.panel.class(), DeviceClass::ChannelAdapter);
    assert_eq!(bench.panel.describe(), "CTCT 127.0.0.1:37992 (not connected)");
    assert_eq!(
        bench.run(&[control(EXTENDED), read(0x02, 9).quiet()]),
        End { residual: 9, ..ends(UnitStatus::FAILED) }
    );
    assert_eq!(bench.sense(1), [0x40]);
}

#[test]
fn the_arguments_must_be_correct() {
    for arguments in [
        &["CTCT", "1000", "127.0.0.1", "3000", "1500"] as &[&str],
        &["CTCT", "3000", "127.0.0.1", "3001"],
        &["CTCT", "3000", "127.0.0.1", "3001", "1500", "9"],
        &["CTCI", "10.0.0.1"],
        &["CTCI", "-t", "20", "10.0.0.1", "10.0.0.2"],
        &["LINK"],
        &[],
    ] {
        let result = Bench::configure("3088", arguments);
        let is_correct = !matches!(result, Err(ConfigurationError::OtherGroup) | Ok(_));
        assert!(is_correct, "{arguments:?}");
    }
}
