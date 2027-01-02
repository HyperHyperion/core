// SPDX-License-Identifier: QPL-1.0

//! Tests of the protocols, and of lines that are connected to each other.

use super::code::APL_TO_HOST;
use super::*;

/// The operation continues until it has a result.
const RUN: &dyn Fn() -> bool = &|| false;
/// Binary Synchronous Communications with the mode that has error information.
const WITH_ERROR_INDEX: u8 = 0x40;

/// Gives bytes to a protocol, and returns the data of each command that completes.
///
/// - `discipline`: the protocol.
/// - `bytes`: the bytes of the other end.
fn replies(discipline: &mut dyn Discipline, bytes: &[u8]) -> Vec<Reply> {
    discipline.receive(bytes);
    std::iter::from_fn(|| discipline.read()).collect()
}

/// Makes the result of a command that reads.
///
/// - `data`: the data.
/// - `ending`: the end of the operation.
fn reply(data: &[u8], ending: Ending) -> Reply {
    Reply { data: data.to_vec(), ending }
}

#[test]
fn blocks_of_text_end_a_command() {
    let mut line = Bisync::default();
    // Idle characters are not data. An answer and the end of the transmission also end a command.
    let input = [0x32, 0x32, 0x02, 0xC1, 0x32, 0x1F, 0xC2, 0x03, 0x10, 0x61, 0x2D, 0x3D, 0x37];
    let data = replies(&mut line, &input);
    assert_eq!(data[0], reply(&[0x02, 0xC1, 0x1F, 0xC2, 0x03], Ending::Complete));
    assert_eq!(data[1], reply(&[0x10, 0x61], Ending::Complete));
    assert_eq!(data[2], reply(&[0x2D], Ending::Complete));
    assert_eq!(data[3], reply(&[0x3D], Ending::Complete));
    assert_eq!(data[4], reply(&[0x37], Ending::Exception));
    // A block can arrive in many parts.
    assert_eq!(replies(&mut line, &[0x02, 0xC1]), []);
    line.set_mode(WITH_ERROR_INDEX);
    assert_eq!(replies(&mut line, &[0x26]), [reply(&[2, 0xC1, 0x26, 0], Ending::Complete)]);
}

#[test]
fn transparent_text_can_contain_control_characters() {
    let mut sender = Bisync::default();
    let mut line = Bisync::default();
    let text = [0x10, 0x02, 0x03, 0x10, 0x37, 0x32];
    let bytes = sender.write(&text).unwrap();
    assert_eq!(bytes, [0x10, 0x02, 0x03, 0x10, 0x10, 0x37, 0x32]);
    // The program must now complete the text.
    assert!(sender.must_write());
    let end = sender.write(&[0x10, 0x03]).unwrap();
    assert!(!sender.must_write());
    assert_eq!(replies(&mut line, &bytes), []);
    let expected = [&text[..], &[0x10, 0x03]].concat();
    assert_eq!(replies(&mut line, &end), [reply(&expected, Ending::Complete)]);
    // After the block, the characters control the line again.
    assert_eq!(replies(&mut line, &[0x37]), [reply(&[0x37], Ending::Exception)]);
}

#[test]
fn the_program_must_read_input_before_it_writes() {
    let mut line = Bisync::default();
    line.receive(&[0x2D]);
    assert_eq!(line.write(&[0x37]), Err(Ending::Exception));
    assert_eq!(line.read(), Some(Ending::Complete.into()));
    // The bytes after the end of a block are not for the line.
    assert_eq!(line.write(&[0x02, 0xC1, 0x03, 0xC2]), Ok(vec![0x02, 0xC1, 0x03]));
}

#[test]
fn the_program_polls_stations() {
    let mut line = Bisync::default();
    let list = [0xC1, 0xC1, 0x2D, 1, 0xC2, 0xC2, 0x2D, 2];
    let mut list = list.into_iter();
    let mut poll = |line: &mut Bisync| match line.poll(&mut || list.next()) {
        Poll::Ask(bytes) => Ok(bytes),
        Poll::End(ending) => Err(ending),
    };
    assert_eq!(poll(&mut line), Ok(vec![0x32, 0x32, 0xC1, 0xC1, 0x2D]));
    line.receive(&[0x32]);
    assert_eq!(line.answer(), None);
    line.receive(&[0x37]);
    assert_eq!(line.answer(), Some(Ending::Complete));
    assert_eq!(poll(&mut line), Ok(vec![0x32, 0x32, 0xC2, 0xC2, 0x2D]));
    line.receive(&[0x32, 0x02, 0xC3, 0x03]);
    assert_eq!(line.answer(), Some(Ending::Skip));
    assert_eq!(line.read(), Some(reply(&[2, 0x02, 0xC3, 0x03], Ending::Complete)));
    assert_eq!(poll(&mut line), Err(Ending::Complete));
    assert!(matches!(line.poll(&mut || Some(0xC1)), Poll::End(Ending::BadList)));
}

/// Makes a start-stop line.
///
/// - `options`: the properties.
fn start_stop(options: StartStopOptions) -> StartStop {
    StartStop::new(options, <&CodePage>::default())
}

#[test]
fn a_teletype_has_even_parity_and_reverse_bits() {
    let mut line = start_stop(StartStopOptions { is_uppercase: true, ..Default::default() });
    // The letter `A` has even parity without the additional bit, and the letter `C` needs it.
    let data = replies(&mut line, b"ac\r\n");
    assert_eq!(data, [reply(&[0x82, 0xC3, 0xB1, 0x50], Ending::Complete)]);
    assert_eq!(line.write(&[0x82, 0xC3, 0xB1, 0x50]), Ok(b"AC\r\n".to_vec()));
    // Two lines need two commands, and a late line feed has no function.
    let data = replies(&mut line, b"A\rC\r");
    assert_eq!(data[0].data, [0x82, 0xB1]);
    assert_eq!(data[1].data, [0xC3, 0xB1]);
    assert_eq!(replies(&mut line, b"\n"), []);
    assert_eq!(replies(&mut line, b"A\r")[0].data, [0x82, 0xB1]);
}

#[test]
fn the_configuration_changes_the_lines() {
    let options = StartStopOptions {
        skipped_output: vec![0x50],
        skipped_input: vec![b'-'],
        edits: true,
        has_break_key: true,
        prefix: vec![1, 2],
        suffix: vec![3],
        returns_carriage: true,
        removes_line_feed: true,
        ..Default::default()
    };
    let mut line = start_stop(options);
    assert_eq!(line.receive(b"AC\x08-\r\n"), b"\r");
    assert_eq!(line.prepare(), Some(Ending::Complete));
    assert_eq!(line.read(), Some(reply(&[1, 2, 0x82, 0xB1, 3], Ending::Complete)));
    assert_eq!(line.write(&[0x82, 0x50]), Ok(b"A".to_vec()));
    line.receive(b"AC\x03");
    assert_eq!(line.read(), Some(Ending::Intervention.into()));
    assert_eq!(line.read(), None);
}

#[test]
fn an_interruption_ends_each_command() {
    let mut line = start_stop(StartStopOptions::default());
    assert_eq!(replies(&mut line, b"A\xFF\xF4"), [Ending::Intervention.into()]);
    line.receive(b"\xFF\xF4");
    // This special line is for an operator who wants attention.
    assert_eq!(line.write(&[0xDF; 3]), Ok(vec![0x7B; 3]));
    assert_eq!(line.write(&[0x82]), Err(Ending::Intervention));
    assert_eq!(line.write(&[0x82]), Ok(b"A".to_vec()));
    line.receive(b"\xFF\xF4");
    assert_eq!(line.prepare(), Some(Ending::Complete));
    assert_eq!(line.prepare(), None);
}

#[test]
fn the_elements_of_a_typewriter_have_all_letters() {
    for code in [Code::ExtendedDecimal, Code::Correspondence, Code::Unchanged] {
        let options =
            StartStopOptions { terminal: Terminal::Selectric(code), ..Default::default() };
        let mut line = start_stop(options);
        let text = b"Port HYPERION to Rust, 2741\r";
        let data = replies(&mut line, text).remove(0).data;
        assert_eq!(data == text, code == Code::Unchanged);
        let shown = line.write(&data).unwrap();
        assert_eq!(shown[..text.len() - 1], text[..text.len() - 1]);
        assert_eq!(line.write(&[0x16]), Ok(vec![0]));
    }
}

#[test]
fn apl_has_characters_that_the_typewriter_prints_twice() {
    let options =
        StartStopOptions { terminal: Terminal::Apl, adds_line_feed: true, ..Default::default() };
    let mut line = start_stop(options);
    // The character with the code E8 is a circle with a bar.
    let data = replies(&mut line, b"\xE8\r").remove(0).data;
    assert_eq!(data[..3], [0xC9, 0xDD, 0xCC]);
    let shown = line.write(&data).unwrap();
    let circle = APL_TO_HOST[0xC9];
    assert_eq!(shown, [circle, 8, 0xE8, b'\r', b'\n']);
    // These two characters have no common character.
    assert_eq!(line.write(&[0xC9, 0xDD, 0xC9]).unwrap()[2], b'?');
}

/// Makes the properties of a line.
///
/// - `address`: see [`Options::address`].
/// - `remote`: see [`Options::remote`].
fn options(address: Option<&str>, remote: Option<SocketAddrV4>) -> Options {
    Options {
        protocol: Protocol::Bisync,
        address: address.map(str::to_owned),
        remote,
        can_call: remote.is_none(),
        read_limit: Some(Duration::from_secs(20)),
        poll_limit: Some(Duration::from_secs(20)),
        greeting: "Welcome".to_owned(),
    }
}

/// Opens a line.
///
/// - `options`: the properties.
fn open(options: Options) -> Line {
    Line::open(options, <&CodePage>::default(), Box::new(|_| {})).unwrap()
}

/// Returns the address of a line.
///
/// - `line`: the line.
fn address(line: &Line) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, line.port().unwrap())
}

#[test]
fn a_line_calls_a_different_line() {
    let called = open(options(Some("127.0.0.1:0"), None));
    let caller = open(options(None, None));
    assert_eq!(caller.enable(RUN), Ending::CannotAnswer);
    assert_eq!(caller.read(true, RUN), Ending::NotEnabled.into());
    assert_eq!(caller.write(&[0x2D]), Ending::Intervention);
    let digits = format!("127D0D0D1D{}C", called.port().unwrap());
    let number = digits.bytes().map(|digit| match digit {
        b'C' | b'D' => 0xF0 | (digit - b'A' + 10),
        _ => 0xF0 | (digit - b'0'),
    });
    let number = number.collect::<Vec<_>>();
    // No program waits for the call, so the other end closes the connection immediately.
    assert_eq!(caller.dial(&number, RUN), Ending::Complete);
    assert_eq!(caller.prepare(RUN), Ending::Intervention);
    assert_eq!(caller.dial(&number, RUN), Ending::IsEnabled);
    caller.disable();
    assert_eq!(caller.dial(&number[..8], RUN), Ending::Intervention);
    thread::scope(|scope| {
        let answer = scope.spawn(|| called.enable(RUN));
        while !called.shared.lock().wants_call {
            thread::yield_now();
        }
        assert_eq!(caller.dial(&number, RUN), Ending::Complete);
        assert_eq!(answer.join().unwrap(), Ending::Complete);
        let ask = scope.spawn(|| called.read(true, RUN));
        assert_eq!(caller.write(&[0x02, 0xC1, 0x03]), Ending::Complete);
        assert_eq!(ask.join().unwrap(), reply(&[0x02, 0xC1, 0x03], Ending::Complete));
    });
    called.disable();
    assert_eq!(caller.read(true, RUN), Ending::Intervention.into());
}

#[test]
fn a_call_is_successful_if_the_other_end_closes_it_immediately() {
    let called = open(options(Some("127.0.0.1:0"), None));
    let caller = open(options(None, None));
    let mut state = caller.shared.lock();
    caller.shared.call(&mut state, address(&called));
    // The start and the end of the connection each change its number.
    let is_open = |state: &mut State| state.number < 2;
    drop(caller.shared.changed.wait_while(state, is_open).unwrap());
    assert_eq!(caller.wait_for_connection(RUN, Ending::Intervention), Ending::Complete);
    assert_eq!(caller.prepare(RUN), Ending::Intervention);
}

#[test]
fn a_leased_line_has_a_fixed_other_end() {
    let unused = {
        let line = open(options(Some("127.0.0.1:0"), None));
        address(&line)
    };
    let first = open(options(Some("127.0.0.1:0"), Some(unused)));
    assert_eq!(first.dial(&[], RUN), Ending::CannotCall);
    assert_eq!(first.enable(RUN), Ending::NoAnswer);
    thread::scope(|scope| {
        // After a call without an answer, the line waits for the other end.
        let waits = scope.spawn(|| first.enable(RUN));
        let second = open(options(None, Some(address(&first))));
        assert_eq!(second.enable(RUN), Ending::Complete);
        assert_eq!(waits.join().unwrap(), Ending::Complete);
        // The connection continues when the program disables the line.
        second.disable();
        assert_eq!(second.enable(RUN), Ending::Complete);
        assert_eq!(second.write(&[0x2D]), Ending::Complete);
        assert_eq!(first.read(true, RUN), reply(&[0x2D], Ending::Complete));
    });
}

#[test]
fn a_program_can_end_an_operation() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let line = open(options(Some("127.0.0.1:0"), None));
    let is_halted = AtomicBool::new(false);
    thread::scope(|scope| {
        let waits = scope.spawn(|| line.enable(&|| is_halted.load(Ordering::Relaxed)));
        is_halted.store(true, Ordering::Relaxed);
        line.waker()();
        assert_eq!(waits.join().unwrap(), Ending::Exception);
    });
}

#[test]
fn the_wait_for_data_has_a_limit() {
    let limits = (Some(Duration::ZERO), Some(Duration::ZERO));
    let called = open(options(Some("127.0.0.1:0"), Some(SocketAddrV4::new(0.into(), 1))));
    let caller = open(Options {
        read_limit: limits.0,
        poll_limit: limits.1,
        ..options(None, Some(address(&called)))
    });
    assert_eq!(caller.enable(RUN), Ending::Complete);
    assert_eq!(caller.read(true, RUN), Ending::TimeOut.into());
    let mut list = [0xC1, 0x2D, 1].into_iter();
    assert_eq!(caller.poll(&mut || list.next(), RUN), Ending::TimeOut);
}
