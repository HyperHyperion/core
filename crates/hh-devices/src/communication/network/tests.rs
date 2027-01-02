// SPDX-License-Identifier: QPL-1.0

//! Tests with the messages of a program that starts the network.

use super::*;

/// The address of the control point in the program.
const CONTROL_POINT: u16 = 0x0800;
/// The addresses of the local and the remote controller, of the unit and of its terminal.
const LOCAL: u16 = 0x3800;
const REMOTE: u16 = 0x4000;
const UNIT: u16 = 0x4002;
const TERMINAL: u16 = 0x4003;
/// The address of an application.
const APPLICATION: u16 = 0x0805;

/// Makes a network.
///
/// - `format`: the format of the addresses.
fn network(format: Format) -> Network {
    Network::new(Options {
        nodes: [Node { subarea: 7, name: *b"LOCAL   " }, Node { subarea: 8, name: *b"REMOTE  " }],
        identification: 0x0170_0017,
        block: 64,
        format,
    })
}

/// Makes a request of the program.
///
/// - `origin`: the address of the sender.
/// - `destination`: the address of the receiver.
/// - `request`: the request, which starts with a code.
fn request(origin: u16, destination: u16, request: &[u8]) -> Unit {
    let properties = [0x0B, 0x80, 0];
    let request = request.to_vec();
    Unit { flags: NORMAL, destination, origin, sequence: 5, properties, request }
}

/// Sends a request of the control point, and returns the data of the response.
///
/// - `network`: the network.
/// - `destination`: the address of the receiver.
/// - `bytes`: the request.
fn control(network: &mut Network, destination: u16, bytes: &[u8]) -> Vec<u8> {
    assert_eq!(network.receive(&request(CONTROL_POINT, destination, bytes)), None);
    let response = network.take_message().unwrap();
    assert_eq!((response.destination, response.origin), (CONTROL_POINT, destination));
    assert_eq!((response.sequence, response.properties), (5, [0x8B, 0x80, 0]));
    response.request
}

/// Starts the controllers.
///
/// - `network`: the network.
fn start(network: &mut Network) {
    assert_eq!(control(network, LOCAL, &[0x11, 2, 9]), b"\x11\x02LOCAL   ");
    assert_eq!(control(network, REMOTE, &[0x11, 2, 9]), b"\x11\x02REMOTE  ");
}

/// Returns a network in which a person uses a terminal without an application.
///
/// - `is_display`: the person has a display.
fn connected(is_display: bool) -> Network {
    let mut network = network(Format::Complete);
    start(&mut network);
    network.connect(is_display);
    let call = network.take_message().unwrap();
    assert_eq!((call.destination, call.origin, call.sequence), (CONTROL_POINT, REMOTE, 1));
    let kind = if is_display { 2 } else { 1 };
    assert_eq!(call.request, [1, 2, 0x84, 0x40, 1, kind, 0, 1, 0x70, 0, 0x17]);
    assert_eq!(control(&mut network, UNIT, &[0x11, 1, 0]), [0x11, 1]);
    assert_eq!(control(&mut network, TERMINAL, &[0x0D, 1, 1]), [0x0D]);
    network
}

#[test]
fn a_contact_has_a_second_answer() {
    let mut network = network(Format::Complete);
    start(&mut network);
    assert_eq!(control(&mut network, LOCAL, &[1, 2, 1, 0x40, 0]), [1, 2, 1]);
    let contacted = network.take_message().unwrap();
    assert_eq!((contacted.origin, contacted.sequence), (LOCAL, 1));
    assert_eq!(contacted.properties, [0x0B, 0, 0]);
    assert_eq!(contacted.request, [1, 2, 0x80, 0x40, 0, 1]);
    assert!(!network.has_message());
}

#[test]
fn the_network_does_not_answer_responses() {
    let mut network = network(Format::Complete);
    let mut response = request(CONTROL_POINT, LOCAL, &[0x11, 2]);
    response.properties[0] |= first::RESPONSE;
    assert_eq!(network.receive(&response), None);
    // The sender of this request wants a response only after an error.
    let mut quiet = request(CONTROL_POINT, LOCAL, &[0x11, 2]);
    quiet.properties[1] = EXCEPTION_RESPONSE;
    assert_eq!(network.receive(&quiet), None);
    assert!(!network.has_message());
}

#[test]
fn a_person_can_connect_before_the_program_starts() {
    let mut network = network(Format::Complete);
    network.connect(true);
    assert!(!network.has_message());
    start(&mut network);
    assert_eq!(control(&mut network, REMOTE, &[1, 2, 0x16, 0x40, 1]), [1, 2, 0x16]);
    assert_eq!(network.take_message().unwrap().request[..3], [1, 2, 0x84]);
    assert_eq!(control(&mut network, REMOTE, &[1, 2, 0x16, 0x40, 1]), [1, 2, 0x16]);
    assert!(!network.has_message());
}

#[test]
fn a_line_goes_to_the_control_point_or_to_the_application() {
    let mut network = connected(false);
    let address = [1, 2, 0x19, 0, 0, 0, 0, 0x40, 3];
    let assign = request(CONTROL_POINT, REMOTE, &address);
    assert_eq!(network.receive(&assign), Some(Action::Welcome(TERMINAL)));
    assert_eq!(network.take_message().unwrap().request, [1, 2, 0x19]);
    network.enter(b"LOGON".to_vec());
    let line = network.take_message().unwrap();
    assert_eq!((line.destination, line.origin), (CONTROL_POINT, TERMINAL));
    assert_eq!((line.properties, &line.request[..]), ([3, 0x80, 0], &b"LOGON"[..]));

    assert_eq!(network.receive(&request(APPLICATION, TERMINAL, &[0x31, 1])), None);
    assert_eq!(network.take_message().unwrap().request, [0x31]);
    network.enter(b"AB".to_vec());
    let line = network.take_message().unwrap();
    assert_eq!((line.destination, line.sequence), (APPLICATION, 1));
    assert_eq!((line.properties, &line.request[..]), ([3, 0x90, 0x20], &b"AB\x0D\x25"[..]));
    network.interrupt();
    let signal = network.take_message().unwrap();
    assert_eq!((signal.flags, &signal.request[..]), (EXPEDITED, &[0xC9, 0, 1][..]));

    // The session ends, but not if the program starts a different one.
    for (reason, destination) in [(2, APPLICATION), (1, CONTROL_POINT)] {
        network.receive(&request(APPLICATION, TERMINAL, &[0x32, reason]));
        network.take_message().unwrap();
        network.enter(Vec::new());
        assert_eq!(network.take_message().unwrap().destination, destination);
    }
}

#[test]
fn a_long_input_is_a_chain() {
    let mut network = connected(true);
    network.receive(&request(APPLICATION, TERMINAL, &[0x31, 1]));
    network.take_message().unwrap();
    // A block has space for 23 bytes after the headers.
    network.enter((0..50).collect());
    let parts = std::iter::from_fn(|| network.take_message()).collect::<Vec<_>>();
    let properties = parts.iter().map(|part| part.properties).collect::<Vec<_>>();
    assert_eq!(properties, [[2, 0x90, 0], [0, 0x90, 0], [1, 0x90, 0x20]]);
    let data = parts.into_iter().flat_map(|part| part.request).collect::<Vec<_>>();
    assert_eq!(data, (0..50).collect::<Vec<_>>());
}

#[test]
fn the_terminal_shows_data() {
    let mut network = connected(true);
    let mut data = request(APPLICATION, TERMINAL, &[0xF5, 0x42]);
    for (properties, is_last) in [([2, 0x90, 0], false), ([1, 0x80, 0], true)] {
        data.properties = properties;
        let action = Action::Show { data: vec![0xF5, 0x42], is_last };
        assert_eq!(network.receive(&data), Some(action));
    }
    let response = network.take_message().unwrap();
    assert_eq!((response.properties, response.request), ([0x83, 0x80, 0], Vec::new()));
    assert!(!network.has_message());
    data.destination = UNIT;
    assert_eq!(network.receive(&data), None);
}

#[test]
fn each_side_can_end_the_connection() {
    let mut network = connected(true);
    network.disconnect();
    let message = network.take_message().unwrap();
    assert_eq!((message.origin, message.sequence), (REMOTE, 2));
    assert_eq!(message.request, [1, 2, 0x81, 0x40, 2, 1]);
    // The program completes the end before the next connection.
    assert!(network.is_ending());
    assert_eq!(control(&mut network, REMOTE, &[1, 2, 2, 0x40, 2]), [1, 2, 2]);
    assert!(network.is_ending());
    assert_eq!(control(&mut network, REMOTE, &[1, 2, 0xF, 0x40, 1]), [1, 2, 0xF]);
    assert!(!network.is_ending());

    let mut network = connected(true);
    let end = request(CONTROL_POINT, TERMINAL, &[0x0E]);
    assert_eq!(network.receive(&end), Some(Action::HangUp));
    assert_eq!(network.receive(&end), None);
    while network.take_message().is_some() {}
    network.disconnect();
    network.enter(vec![1]);
    assert!(!network.has_message());
}

#[test]
fn a_local_controller_does_not_call() {
    let mut network = network(Format::Local(0x1800));
    network.connect(true);
    network.disconnect();
    assert!(!network.has_message());
}

#[test]
fn a_program_that_does_not_read_loses_messages() {
    let mut network = connected(true);
    for _ in 0..1000 {
        network.receive(&request(CONTROL_POINT, LOCAL, &[1, 2, 0x0A]));
        network.enter(vec![1]);
    }
    assert_eq!(
        std::iter::from_fn(|| network.take_message()).count(),
        LARGEST_QUEUE + LARGEST_INPUT
    );
}
