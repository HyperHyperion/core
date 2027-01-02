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

/// Makes two adapters that are connected with each other.
///
/// - `options`: the arguments after the ports.
fn linked(options: &[&str]) -> [Bench; 2] {
    let benches = loop {
        let ports = [(); 2].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
        let [one, two] = ports.map(|port| port.local_addr().unwrap().port().to_string());
        let sides = [(&one, &two), (&two, &one)].map(|(this, other)| {
            let arguments = [&[this.as_str(), "127.0.0.1", other], options].concat();
            Bench::configure("CTCE", &arguments)
        });
        // A different test can take a port before the adapter opens it.
        match sides {
            [Ok(one), Ok(two)] => break [one, two],
            [Err(ConfigurationError::Host { .. }), _]
            | [_, Err(ConfigurationError::Host { .. })] => {}
            [Err(error), _] | [_, Err(error)] => panic!("{error}"),
        }
    };
    for bench in &benches {
        while bench.panel.describe().contains("not connected") {
            std::thread::yield_now();
        }
    }
    benches
}

/// The status of a program that must answer the other side.
const ATTENTION: End = ends(UnitStatus::ATTENTION);

#[test]
fn a_command_waits_for_the_other_program() {
    let [one, two] = linked(&[]);
    one.start(&[write(0x01, b"first"), read(0x02, 9).quiet()]);
    assert_eq!(two.status(), ATTENTION);
    // The last command of the other side is `WRITE`. The program does not get the same status
    // again, because this chain of commands completes the command of the other side.
    two.start(&[read(0x14, 1), read(0x02, 9).quiet(), write(0x01, b"and answer")]);
    assert_eq!(two.status(), GOOD);
    assert_eq!((two.data(0, 1), two.data(1, 5)), (vec![0x01], b"first".to_vec()));
    assert_eq!(one.status(), GOOD);
    assert_eq!(one.data(1, 9), b"and answe");

    // A command that waits for any command needs no attention.
    two.start(&[control(0xE3), read(0x14, 1), read(0x0C, 3)]);
    while one.run(&[read(0x14, 1)]) != GOOD || one.data(0, 1) != [0xE3] {}
    one.start(&[control(0x07), write(0x01, b"abc")]);
    assert_eq!((two.status(), two.data(1, 1)), (GOOD, vec![0x07]));
    assert_eq!(one.status(), GOOD);
}

#[test]
fn the_end_of_a_file_is_an_unusual_condition() {
    let [one, two] = linked(&["FICON"]);
    let end = ends(UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION);
    assert_eq!(one.run(&[read(0xE4, 12)]), GOOD);
    assert_eq!(one.data(0, 12), [0xFF, 0x30, 0x88, 0x1E, 0, 0, 0, 0, 0x40, 0xC4, 0, 0x80]);
    // In the extended mode, each side must know that the other one is ready.
    assert_eq!(one.run(&[control(0x03)]), End { residual: 1, ..ends(UnitStatus::UNIT_CHECK) });
    assert_eq!(two.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(two.run(&[control(0x03)]), GOOD);
    assert_eq!(one.status(), ends(UnitStatus::DEVICE_END));
    one.start(&[read(0x02, 5).quiet()]);
    assert_eq!(two.status(), ATTENTION);
    assert_eq!(two.run(&[control(0x81), control(0x81)]).unit, UnitStatus::COMPLETE);
    assert_eq!(one.status(), end);
    assert_eq!(one.run(&[read(0x02, 5)]), end);
}

#[test]
fn a_reset_ends_the_command_of_the_other_side() {
    let [one, two] = linked(&[]);
    one.start(&[read(0x02, 5).quiet()]);
    assert_eq!(two.status(), ATTENTION);
    two.start(&[control(0xE3)]);
    assert_eq!(two.status(), GOOD);
    two.halt();
    two.status();
    assert_eq!(one.status(), End { residual: 5, ..ends(UnitStatus::FAILED) });
    assert_eq!(one.sense(2), [0x41, 0]);
    // The commands of the two sides operate again.
    one.start(&[read(0x02, 2)]);
    assert_eq!(two.status(), ATTENTION);
    assert_eq!(two.run(&[write(0x01, b"ok")]), GOOD);
    assert_eq!(one.status(), GOOD);

    one.start(&[read(0x02, 5).quiet()]);
    assert_eq!(two.status(), ATTENTION);
    drop(two);
    assert_eq!(one.status(), End { residual: 5, ..ends(UnitStatus::FAILED) });
    assert_eq!(one.sense(2), [0x41, 0]);
}

#[test]
#[ignore = "opens a network adapter"]
fn the_program_gets_an_attention_if_there_are_messages() {
    let bench = Bench::new("LCS", &["-e", "SNA"]);
    assert!(bench.panel.describe().starts_with("LCS SNA port 0 ("));
    // The program starts the network, and then reads the reply.
    let start = [&[0, 22, 0, 0, 0x41], &[0; 19][..]].concat();
    assert_eq!(bench.run(&[control(EXTENDED), write(0x01, &start)]), GOOD);
    assert_eq!(bench.status().unit, UnitStatus::ATTENTION);
    assert_eq!(bench.run(&[read(0x02, 200).quiet()]), End { residual: 174, ..GOOD });
    assert_eq!(bench.data(0, 6), [0, 24, 0, 0, 0x41, 0x80]);

    // After the command `CONTROL`, the program gets only control data.
    let stop = [&[0; 8], &[0, 20, 4, 0, 0, 12, 0x0C, 0x98, 0, 3][..], &[0; 10], &[0; 2]].concat();
    let steps = [control(0x17), write(0x01, &stop), read(0x02, 200).quiet()];
    assert_eq!(bench.run(&steps), End { residual: 192, ..GOOD });
    assert_eq!(bench.status().unit, UnitStatus::ATTENTION);
    let steps = [control(0x14), write(0x01, &[0; 8]), read(0x02, 200).quiet()];
    assert_eq!(bench.run(&steps), End { residual: 158, ..GOOD });
    assert_eq!(bench.data(2, 16), [0, 34, 8, 0, 0, 0, 0, 0, 0, 32, 4, 0, 0, 24, 0xCC, 0x98]);
}
