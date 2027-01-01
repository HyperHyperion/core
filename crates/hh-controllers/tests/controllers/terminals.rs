// SPDX-License-Identifier: QPL-1.0

//! Tests of the consoles that have a connection through a network. Each test has a client that
//! uses the Telnet protocol.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::{ConfigurationError, DeviceClass};

use crate::support::{Bench, End, GOOD, control, ends, guest, read, write};

/// The mark at the end of a record.
const END: [u8; 2] = [0xFF, 0xEF];
/// The commands of the channel.
const WRITE: u8 = 0x01;
const READ_BUFFER: u8 = 0x02;
const ERASE_WRITE: u8 = 0x05;
const READ_MODIFIED: u8 = 0x06;
/// The address of the cursor, row 2 and column 1.
const CURSOR: [u8; 2] = [0xC1, 0x50];

/// A client of the terminals.
struct Client(TcpStream);

impl Client {
    /// Connects to the terminal server, and answers its questions.
    ///
    /// - `bench`: the machine.
    /// - `names`: the types of the terminal. The client gives the next one after each question.
    fn connect(bench: &Bench, names: &[&str]) -> Self {
        let port = bench.terminals.open("127.0.0.1:0").unwrap().unwrap();
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut client = Self(stream);
        client.expect(&[0xFF, 0xFD, 24]);
        client.send(&[0xFF, 0xFB, 24]);
        for name in names {
            client.expect(&[0xFF, 0xFA, 24, 1, 0xFF, 0xF0]);
            client.send(&[&[0xFF, 0xFA, 24, 0], name.as_bytes(), &[0xFF, 0xF0]].concat());
        }
        client
    }

    /// Connects a display, and returns its first screen.
    ///
    /// - `bench`: the machine.
    /// - `name`: the type of the terminal.
    fn display(bench: &Bench, name: &str) -> (Self, Vec<u8>) {
        let mut client = Self::connect(bench, &[name]);
        client.expect(&[255, 251, 0, 255, 253, 0, 255, 251, 25, 255, 253, 25]);
        client.send(&[255, 253, 0, 255, 251, 0, 255, 253, 25, 255, 251, 25]);
        let logo = client.receive(&END);
        (client, logo)
    }

    /// Connects a typewriter, and returns its first lines.
    ///
    /// - `bench`: the machine.
    /// - `name`: the type of the terminal.
    fn typewriter(bench: &Bench, name: &str) -> (Self, String) {
        let mut client = Self::connect(bench, &[name]);
        client.expect(&[255, 253, 1]);
        client.send(&[255, 252, 1]);
        let text = client.receive(b"\r\n");
        let text = [text, client.receive(b"\r\n")].join(&b'|');
        (client, String::from_utf8(text).unwrap())
    }

    /// Sends bytes.
    ///
    /// - `bytes`: the bytes.
    fn send(&mut self, bytes: &[u8]) {
        self.0.write_all(bytes).unwrap();
    }

    /// Sends the data of a display terminal.
    ///
    /// - `data`: the data.
    fn send_record(&mut self, data: &[u8]) {
        self.send(&[data, &END].concat());
    }

    /// Returns the bytes before a mark, and removes the mark.
    ///
    /// - `mark`: the mark.
    fn receive(&mut self, mark: &[u8]) -> Vec<u8> {
        let (mut bytes, mut byte) = (Vec::new(), [0]);
        while !bytes.ends_with(mark) {
            self.0.read_exact(&mut byte).unwrap();
            bytes.extend(byte);
        }
        bytes.truncate(bytes.len() - mark.len());
        bytes
    }

    /// Reads bytes, which must have a value.
    ///
    /// - `expected`: the value.
    fn expect(&mut self, expected: &[u8]) {
        let mut bytes = vec![0; expected.len()];
        self.0.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
    }

    /// Returns true if the server closed the connection.
    fn is_closed(&mut self) -> bool {
        matches!(self.0.read(&mut [0]), Ok(0) | Err(_))
    }
}

/// Makes a machine with a display that has a client. The client does not need the first screen.
///
/// - `name`: the type of the terminal.
fn with_display(name: &str) -> (Bench, Client) {
    let bench = Bench::new("3270", &[]);
    let (client, _) = Client::display(&bench, name);
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    (bench, client)
}

#[test]
fn a_display_shows_the_logo_and_reports_that_it_is_ready() {
    let bench = Bench::new("3270", &[]);
    assert_eq!(bench.run(&[control(0x03)]).unit, UnitStatus::UNIT_CHECK);
    assert_eq!(bench.sense(1), [0x40]);
    assert_eq!(bench.run(&[read(0xE4, 7)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x32, 0x74, 0x1D, 0x32, 0x78, 0x02]);

    let (_client, logo) = Client::display(&bench, "IBM-3278-2");
    assert_eq!(logo[..2], [0xF5, 0x42]);
    let number = guest("0:000C");
    assert!(logo.windows(number.len()).any(|part| part == number));
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(bench.panel.describe(), "127.0.0.1");
    assert_eq!(bench.panel.class(), DeviceClass::Display);
}

#[test]
fn a_program_writes_to_a_display() {
    let (bench, mut client) = with_display("IBM-3278-2");
    let steps = [
        write(ERASE_WRITE, &[0xC3, 0x11, 0xC1, 0x50, 0xC1, 0xFF]),
        write(WRITE, &[0xC2, 0xC3]),
        write(WRITE, &[0xC2, 0x11, 0x40, 0x40]),
        control(0x0F),
        control(0x4B),
        read(0x04, 1),
    ];
    assert_eq!(bench.run(&steps), GOOD);
    client.expect(&[0xF5, 0xC3, 0x11, 0xC1, 0x50, 0xC1, 0xFF, 0xFF, 0xFF, 0xEF]);
    // The second command starts after the two characters of the first one.
    assert_eq!(client.receive(&END), [0xF1, 0xC2, 0x11, 0xC1, 0xD2, 0xC3]);
    assert_eq!(client.receive(&END), [0xF1, 0xC2, 0x11, 0x40, 0x40]);
    assert_eq!(client.receive(&END), [0x6F]);

    // The two parts of a data chain are one record.
    let steps = [write(WRITE, &[0xC3]).chain_data(), write(0, &[0x13])];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(client.receive(&END), [0xF1, 0xC3, 0x13]);
    assert_eq!(bench.run(&[write(0x07, &[0])]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x80]);
}

#[test]
fn the_operator_sends_the_fields() {
    let (bench, mut client) = with_display("IBM-3279-2-E");
    let fields = [&[0x7D][..], &CURSOR, &[0x11, 0xC1, 0x50, 0x81, 0x82]].concat();
    client.send_record(&fields);
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
    let end = bench.run(&[read(READ_MODIFIED, 20)]);
    assert_eq!(end, End { channel: ChannelStatus::INCORRECT_LENGTH, residual: 12, ..GOOD });
    assert_eq!(bench.data(0, 8), fields);

    // After the program got the fields, a command asks the terminal for them.
    bench.start(&[read(READ_MODIFIED, 4)]);
    assert_eq!(client.receive(&END), [0xF6]);
    client.send_record(&[0x60, 0x40, 0x40, 0x11, 0x40]);
    assert_eq!(bench.status().channel, ChannelStatus::INCORRECT_LENGTH);
    // The last byte is from the first command.
    assert_eq!(bench.data(0, 5), [0x60, 0x40, 0x40, 0x11, 0xC1]);
}

#[test]
fn a_program_reads_the_screen_from_a_position() {
    let (bench, mut client) = with_display("IBM-3278-2");
    let screen = [&[0x60][..], &CURSOR, &[0x1D, 0x60, 0xC1, 0xC2, 0xC3]].concat();
    // The write command goes to position 2.
    bench.start(&[write(WRITE, &[0xC2, 0x11, 0x40, 0xC2]), read(READ_BUFFER, 5)]);
    client.receive(&END);
    assert_eq!(client.receive(&END), [0xF2]);
    client.send_record(&screen);
    assert_eq!(bench.status(), GOOD);
    assert_eq!(bench.data(1, 5), [0x60, 0xC1, 0x50, 0xC2, 0xC3]);
}

#[test]
fn only_an_extended_display_has_structured_fields() {
    let query = [0x00, 0x05, 0x01, 0xFF, 0x02];
    let (bench, _client) = with_display("IBM-3278-2");
    assert_eq!(bench.run(&[write(0x11, &query)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x01]);

    let (bench, mut client) = with_display("IBM-DYNAMIC");
    assert_eq!(bench.run(&[write(0x11, &query)]), GOOD);
    client.expect(&[0xF3, 0x00, 0x05, 0x01, 0xFF, 0xFF, 0x02, 0xFF, 0xEF]);
    client.send_record(&[0x88, 0x00, 0x04, 0x81, 0x80]);
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
    assert_eq!(bench.run(&[read(READ_MODIFIED, 5)]), GOOD);
    assert_eq!(bench.data(0, 5), [0x88, 0x00, 0x04, 0x81, 0x80]);
}

#[test]
fn a_program_can_stop_a_read_command() {
    let (bench, mut client) = with_display("IBM-3278-2");
    bench.start(&[read(READ_BUFFER, 5)]);
    assert_eq!(client.receive(&END), [0xF2]);
    bench.halt();
    bench.status();
    client.send_record(&[0x60, 0x40, 0x40]);
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
}

#[test]
fn a_client_can_go_away_and_come_back() {
    let (bench, mut client) = with_display("IBM-3278-2");
    bench.start(&[read(READ_BUFFER, 5)]);
    assert_eq!(client.receive(&END), [0xF2]);
    drop(client);
    assert_eq!(bench.status().unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x08]);
    assert_eq!(bench.run(&[control(0x03)]).unit, UnitStatus::UNIT_CHECK);
    assert_eq!(bench.panel.describe(), "");

    let (_first, _) = Client::display(&bench, "IBM-3278-2");
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    let (_second, message) = Client::display(&bench, "IBM-3278-2");
    let text = guest("No 3270 device is available");
    assert!(message.ends_with(&text));
}

#[test]
fn a_client_can_select_a_terminal() {
    for (arguments, name, is_accepted) in [
        (&[][..], "ibm-3278-2@00c", true),
        (&[], "IBM-3278-2@00D", false),
        (&[], "IBM-3278-2@TSO", false),
        (&["tso"], "IBM-3278-2@Tso", true),
        (&["tso"], "IBM-3278-2@c", true),
        (&["tso"], "IBM-3278-2", false),
        (&["*", "127.0.0.0", "255.0.0.0"], "IBM-3278-2", true),
        (&["*", "127.0.0.2"], "IBM-3278-2", false),
    ] {
        let bench = Bench::new("3270", arguments);
        let (_client, screen) = Client::display(&bench, name);
        let text = guest(" available");
        let is_rejected = screen.windows(text.len()).any(|part| part == text);
        assert_eq!(!is_rejected, is_accepted, "{arguments:?} {name}");
    }
}

#[test]
fn the_configuration_must_be_correct() {
    for (arguments, wrong) in [
        (&["123"][..], 1),
        (&["ninechars"], 1),
        (&["*", "host"], 2),
        (&["*", "10.0.0.1", "255.0.0.0"], 3),
        (&["*", "10.0.0.0", "255.0.0.0", "x"], 4),
    ] {
        match Bench::configure("3270", arguments).err() {
            Some(ConfigurationError::Argument { position, .. }) => assert_eq!(position, wrong),
            _ => panic!("{arguments:?}"),
        }
    }
    let bench = Bench::new("3215", &["noprompt", "ops", "10.0.0.0", "255.0.0.0"]);
    assert_eq!(bench.panel.describe(), "OPS 10.0.0.0 mask 255.0.0.0 noprompt");
}

#[test]
fn the_server_asks_for_the_next_type() {
    let bench = Bench::new("3270", &[]);
    let mut client = Client::connect(&bench, &["IBM-5555-C01", "IBM-5555-B01", "IBM-3278-3"]);
    client.expect(&[255, 251, 0]);

    let bench = Bench::new("3270", &[]);
    let mut client = Client::connect(&bench, &["IBM-5555-C01", "IBM-5555-C01"]);
    assert!(client.is_closed());
}

#[test]
fn a_printer_gets_data_but_does_not_ask_for_attention() {
    let bench = Bench::new("3287", &[]);
    let mut client = Client::connect(&bench, &["IBM-3287-1"]);
    client.expect(&[255, 251, 0, 255, 253, 0, 255, 251, 25, 255, 253, 25]);
    while bench.run(&[write(WRITE, &[0xC8, 0xC1])]).unit != UnitStatus::COMPLETE {}
    assert_eq!(client.receive(&END), [0xF1, 0xC8, 0xC1]);
    assert_eq!(bench.run(&[read(0xE4, 7)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x32, 0x74, 0x1D, 0x32, 0x87, 0x01]);
}

#[test]
fn a_typewriter_sends_lines() {
    let bench = Bench::new("1052", &[]);
    let (mut client, greeting) = Client::typewriter(&bench, "VT100");
    assert!(greeting.ends_with("|This terminal is the device 000C"), "{greeting}");
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    let steps = [write(0x01, &guest("a")), control(0x0B), write(0x09, &guest("b"))];
    assert_eq!(bench.run(&steps), GOOD);
    client.expect(b"a\x07b\r\n");

    // The server keeps the second line until the program read the first one.
    client.send(b"wrong\r\0one\xFF\xF7e\r\ntwo\r\n");
    for line in ["one", "two"] {
        assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
        assert_eq!(bench.run(&[read(0x0A, 3)]), GOOD);
        assert_eq!(bench.data(0, 3), guest(line));
    }

    bench.start(&[read(0x0A, 130).quiet()]);
    assert_eq!(client.receive(b"\r\n"), b"000C: type a line");
    client.send(&[&[b'x'; 200][..], b"\r\n"].concat());
    assert_eq!(bench.status(), GOOD);
    assert_eq!(bench.data(0, 130), guest(&"x".repeat(130)));
}

#[test]
fn the_operator_of_a_typewriter_can_interrupt_the_program() {
    let bench = Bench::new("3215", &[]);
    let (mut client, _) = Client::typewriter(&bench, "xterm");
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    client.send(&[0xFF, 0xF3]);
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION | UnitStatus::UNIT_EXCEPTION));
    bench.start(&[read(0x0A, 10)]);
    client.receive(b"\r\n");
    client.send(&[0xFF, 0xF4]);
    assert_eq!(bench.status().unit, UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION);
    bench.start(&[read(0x0A, 10)]);
    client.receive(b"\r\n");
    drop(client);
    assert_eq!(bench.status().unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x40]);
}
