// SPDX-License-Identifier: QPL-1.0

//! Tests of the network cards, without a network of the host.

use hh_channel::UnitStatus;
use hh_controllers::{ConfigurationError, DeviceClass};

use crate::support::{Bench, GOOD, control, read, write};

/// The commands that write a message and read an answer.
const WRITE: u8 = 0x01;
const READ: u8 = 0x02;
/// The commands for the description of the interface.
const SET_INTERFACE: u8 = 0x81;
const READ_NODE: u8 = 0x82;
/// The command for the configuration data.
const READ_CONFIGURATION: u8 = 0xFA;

/// The number of the test device.
const LAST_BYTE: u8 = crate::support::DEVICE as u8;

/// Makes a card.
fn card() -> Bench {
    Bench::group("OSA", &["chpid", "4F"], 3).unwrap()
}

/// Makes the identification of the program.
///
/// - `kind`: the number that tells if the device reads or writes.
/// - `port`: the port.
fn identification(kind: u8, port: u8) -> Vec<u8> {
    let start = [0, 0, 0x80, 0, 0, 0, 0, 1, kind, 1, 1, 0x80 | port];
    [&start[..], b"HOST", &[0xFF; 6], b"PORTNAME", &[0x0E, 0x22, 0, 0x22]].concat()
}

#[test]
fn the_card_identifies_itself() {
    let bench = card();
    assert_eq!(bench.panel.class(), DeviceClass::NetworkCard);
    assert_eq!(bench.panel.describe(), "OSA not open");
    assert_eq!(bench.run(&[read(0xE4, 28)]), GOOD);
    assert_eq!(bench.data(0, 12), [0xFF, 0x17, 0x31, 1, 0x17, 0x32, 1, 0, 0x40, 0xFA, 0, 0x80]);

    assert_eq!(bench.run(&[read(READ_CONFIGURATION, 128)]), GOOD);
    let data = bench.data(0, 128);
    assert_eq!(data[..4], [0xD0, 1, 6, 0]);
    assert_eq!(data[4..13], [0xF0, 0xF0, 0xF1, 0xF7, 0xF3, 0xF2, 0xF0, 0xF0, 0xF1]);
    assert_eq!(data[13..18], [0xC8, 0xD9, 0xC3, 0xE9, 0xE9]);
    assert_eq!(data[28..32], [0xF0, 0xF1, 0x4F, LAST_BYTE]);
    assert_eq!((data[32], data[62], data[64], data[94]), (0xD0, 0x4F, 0xF0, 0x4F));
    assert_eq!(data[96..100], [0x80, 0, 0x4F, LAST_BYTE]);
}

#[test]
fn the_card_describes_its_interface() {
    let bench = card();
    let steps =
        |selector| [write(SET_INTERFACE, &[0xB0, selector, 0, 0]), read(READ_NODE, 64).quiet()];
    assert_eq!(bench.run(&steps(0)), GOOD);
    let data = bench.data(1, 64);
    assert_eq!((data[3], data[30]), (0xFF, 0x4F));
    assert_eq!(data[32..36], [0x20, 0, 0x4F, LAST_BYTE]);
    assert_eq!(bench.run(&steps(1)).residual, 32);
    for incorrect in [&steps(3)[..1], &steps(0)[1..]] {
        assert_eq!(bench.run(incorrect).unit, UnitStatus::FAILED);
        assert_eq!(bench.sense(1), [0x80]);
    }
}

#[test]
fn the_program_gets_the_answer_to_its_identification() {
    let mut bench = card();
    assert_eq!(bench.run(&[read(READ, 99).quiet()]).unit, UnitStatus::RETRY);
    for (device, kind) in [(0, 0x19), (1, 0x15)] {
        bench.select(device);
        assert_eq!(bench.run(&[write(WRITE, &identification(kind, 0))]), GOOD);
        assert_eq!(bench.run(&[read(READ, 34)]), GOOD);
        let answer = bench.data(0, 34);
        assert_eq!(
            answer[..16],
            [0, 0, 0x80, 0, 0, 0, 0, 1, kind & !3 | 2, 1, 1, 0xC0, 0xD8, 0xC5, 0xE3, 0xF1]
        );
        assert_eq!(answer[16..22], [2, 1, 0xC8, 0xD9, 0xC3, 0xF1]);
        assert_eq!(answer[22..30], *b"PORTNAME");
    }
    // The program waits for an answer until it ends the command.
    bench.start(&[read(READ, 34)]);
    bench.halt();
    assert_eq!(bench.status().unit, UnitStatus(0));

    assert_eq!(bench.run(&[write(WRITE, &identification(0x15, 1))]), GOOD);
    assert_eq!(bench.window.take(), ["the card does not have port 1"]);
}

#[test]
fn a_card_needs_three_devices() {
    let bench = Bench::group("QETH", &[], 2).unwrap();
    assert_eq!(bench.run(&[read(READ_CONFIGURATION, 128)]), GOOD);
    assert_eq!(bench.run(&[write(WRITE, &identification(0x19, 0))]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x40]);
}

#[test]
fn the_queues_must_exist_before_the_program_activates_them() {
    let bench = card();
    // The record has one input queue, but it does not describe it.
    let mut record = [0; 0x40];
    record[5] = 1;
    for command in [control(0x1F), write(0x1B, &record), control(0x14)] {
        assert_eq!(bench.run(&[command]).unit, UnitStatus::FAILED);
        assert_eq!(bench.sense(1), [0x80]);
    }
}

#[test]
fn the_arguments_must_be_correct() {
    for arguments in [
        &["ipaddr"] as &[&str],
        &["ipaddr", "fe80::1"],
        &["ipaddr", "10.0.0.1/33"],
        &["ipaddr6", "fe80::1/129"],
        &["netmask", "255.0.255.0"],
        &["hwaddr", "00:00:00:00:00:01"],
        &["mtu", "59"],
        &["chpid", "100"],
        &["tap0"],
    ] {
        let result = Bench::configure("OSD", arguments);
        assert!(matches!(result, Err(ConfigurationError::Argument { .. })), "{arguments:?}");
    }
}
