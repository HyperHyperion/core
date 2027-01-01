// SPDX-License-Identifier: QPL-1.0

//! Tests of the card readers and of the card punch.

use std::io::{Read, Write};
use std::net::TcpStream;

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::PanelError;

use crate::support::{Bench, End, GOOD, TestFile, control, ends, guest, read, write};

/// Returns an address for a socket that no program uses.
fn free_address() -> String {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string()
}

#[test]
fn a_program_reads_cards_until_the_reader_is_empty() {
    let deck = TestFile::new("read", b"first\nsecond\nthird\n");
    let bench = Bench::new("3505", &[deck.path()]);
    assert_eq!(bench.panel.describe(), format!("{} intrq", deck.path()));
    // The command codes select different stackers.
    assert_eq!(bench.run(&[read(0x02, 80), read(0x42, 80)]), GOOD);
    assert_eq!(bench.data(0, 80), guest(&format!("{:<80}", "first")));
    assert_eq!(bench.data(1, 6), guest("second"));
    let short = End { channel: ChannelStatus::INCORRECT_LENGTH, ..GOOD };
    assert_eq!(bench.run(&[read(0x02, 5)]), short);
    assert_eq!(bench.data(0, 5), guest("third"));

    let end = bench.run(&[read(0x02, 80).quiet()]);
    assert_eq!(end, End { unit: UnitStatus::FAILED, residual: 80, ..GOOD });
    assert_eq!(bench.sense(4), [0x40, 0x10, 0, 0]);
    assert!(bench.panel.describe().ends_with("(empty)"));
    // The reader also tells that it is empty if there was no error.
    assert_eq!(bench.sense(4), [0x40, 0x10, 0, 0]);
    assert_eq!(bench.run(&[control(0x03)]).unit, UnitStatus::FAILED);
}

#[test]
fn the_end_of_a_file_can_be_a_unit_exception() {
    let deck = TestFile::new("end", b"card\n");
    let bench = Bench::new("2501", &[deck.path(), "EOF", "ascii"]);
    let end = bench.run(&[read(0x02, 80), read(0x02, 80).quiet()]);
    assert_eq!(end.unit, UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION);
}

#[test]
fn a_reader_rejects_the_commands_that_it_does_not_have() {
    let deck = TestFile::new("reject", b"card\n");
    let bench = Bench::new("1442", &[deck.path()]);
    for step in [write(0x01, &[0]), read(0xE4, 7)] {
        assert_eq!(bench.run(&[step]).unit, UnitStatus::FAILED);
        assert_eq!(bench.sense(1), [0x80]);
    }
    // A command that only moves a card does not read it.
    assert_eq!(bench.run(&[control(0x23), read(0x02, 80)]), GOOD);
}

#[test]
fn a_socket_supplies_cards() {
    let address = free_address();
    let bench = Bench::new("3505", &[&address, "sockdev"]);
    assert_eq!(bench.sense(4), [0x40, 0x10, 0, 0]);
    let mut client = TcpStream::connect(&address).unwrap();
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    bench.start(&[read(0x02, 80)]);
    client.write_all(b"from a client\n").unwrap();
    assert_eq!(bench.status(), GOOD);
    assert_eq!(bench.data(0, 13), guest("from a client"));
    // The program can stop a command that waits for the client.
    bench.start(&[read(0x02, 80)]);
    bench.halt();
    bench.status();
}

#[test]
fn a_program_punches_cards() {
    let cards = TestFile::new("punch", b"");
    let bench = Bench::new("3525", &[cards.path(), "ascii"]);
    let steps = [write(0x01, &guest("one")), control(0x03), write(0x41, &guest("two "))];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(cards.text(), "one\ntwo\n");
    assert_eq!(bench.run(&[read(0xE4, 7)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x35, 0x05, 0x01, 0x35, 0x25, 0x01]);
    assert_eq!(bench.run(&[read(0x02, 80)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x80]);
}

#[test]
fn the_operator_can_stop_a_punch() {
    let cards = TestFile::new("stop", b"");
    let bench = Bench::new("3525", &[cards.path()]);
    assert_eq!(bench.panel.start(), Err(PanelError::NotStopped));
    bench.panel.stop().unwrap();
    assert!(bench.panel.describe().ends_with("ebcdic (stopped)"));
    assert_eq!(bench.run(&[write(0x01, &[0xC1]).quiet()]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x40]);
    bench.panel.start().unwrap();
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(bench.run(&[write(0x01, &[0xC1])]), GOOD);
}

#[test]
fn a_punch_can_send_cards_to_a_socket() {
    let address = free_address();
    let bench = Bench::new("3525", &[&address, "sockdev", "ascii"]);
    assert_eq!(bench.run(&[write(0x01, &guest("x"))]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x40]);
    let mut client = TcpStream::connect(&address).unwrap();
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(bench.run(&[write(0x01, &guest("card"))]), GOOD);
    let mut card = [0; 5];
    client.read_exact(&mut card).unwrap();
    assert_eq!(&card, b"card\n");
}

#[test]
fn incorrect_arguments_are_errors() {
    let deck = TestFile::new("arguments", b"");
    let file = deck.path();
    for (name, arguments, text) in [
        ("9999", &[][..], "the device type \"9999\" does not exist"),
        ("3505", &["/does/not/exist"], "the host cannot open \"/does/not/exist\""),
        ("3505", &[file, "other"], "argument 2, \"other\", is not correct"),
        ("3505", &[file, "ascii", "ebcdic"], "cannot be used together"),
        ("3505", &["*", "sockdev"], "the address is missing"),
        ("3525", &[], "the file is missing"),
        ("3525", &[file, "sockdev", "append"], "cannot be used together"),
        ("3525", &[file, "eof"], "the device does not have this argument"),
    ] {
        let error = Bench::configure(name, arguments).err().unwrap().to_string();
        assert!(error.contains(text), "{error}");
    }
}
