// SPDX-License-Identifier: QPL-1.0

//! Tests with two adapters. Each one gets the frames of the other one.

use std::cell::RefCell;
use std::sync::atomic::AtomicUsize;

use super::*;

/// A program with its adapter.
struct Program {
    node: Node,
    mac: MacAddress,
    /// The number of times that the adapter told the program about data.
    calls: Arc<AtomicUsize>,
}

impl Program {
    /// Makes a program that started its adapter.
    ///
    /// - `last`: the last byte of its address.
    fn new(last: u8) -> Self {
        let program = Self::stopped(last);
        program.tell(Start::Single, &[(COMMAND, &[0x41, 0, 0, 1, 0, 0, 0, 0])]);
        program.tell(Start::Single, &[(COMMAND, &[0x44, 0, 0, 2, 0, 0, 0, 0])]);
        assert_eq!(program.messages().len(), 2);
        program
    }

    /// Makes a program that did not start its adapter.
    ///
    /// - `last`: the last byte of its address.
    fn stopped(last: u8) -> Self {
        let node = Node::new(2);
        let calls = Arc::<AtomicUsize>::default();
        let counter = Arc::clone(&calls);
        node.on_data(Box::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        Self { node, mac: MacAddress([2, 0, 0, 0, 0, last]), calls }
    }

    /// Writes frames, and returns the frames for the network.
    ///
    /// - `start`: the first command of the channel program.
    /// - `frames`: the type and the data of each frame.
    fn tell(&self, start: Start, frames: &[(u8, &[u8])]) -> Vec<Vec<u8>> {
        let mut block = Vec::new();
        frames.iter().for_each(|(kind, data)| append(&mut block, *kind, 0, data));
        block.extend([0; END]);
        if start != Start::Single {
            block.splice(..0, [9; CONTROL]);
        }
        let sent = RefCell::new(Vec::new());
        let send = |data: &[u8]| {
            sent.borrow_mut().push(data.to_vec());
            Ok(())
        };
        self.node.write(start, &block, self.mac, &send).unwrap();
        sent.into_inner()
    }

    /// Writes one message, and returns the frame for the network if there is one.
    ///
    /// - `kind`: the type.
    /// - `first`: the first part, after the lengths and the type.
    /// - `second`: the second part.
    fn say(&self, kind: u16, first: &[u8], second: &[u8]) -> Option<Vec<u8>> {
        let lengths = [6 + first.len() as u16, kind, second.len() as u16].map(u16::to_be_bytes);
        let message = [lengths.as_flattened(), first, second].concat();
        self.tell(Start::Control, &[(MESSAGE, &message)]).pop()
    }

    /// Returns the messages that the program can read, without their headers.
    fn messages(&self) -> Vec<Vec<u8>> {
        let mut block = Vec::new();
        self.node.read(Start::Single, &mut block);
        let (mut at, mut messages) = (0, Vec::new());
        while let Some(frame) = frame_at(&block, at).unwrap() {
            assert_eq!(frame.next % 2, 0);
            messages.push(block[at + HEADER..frame.next].to_vec());
            at = frame.next;
        }
        messages
    }

    /// Returns the only message: its type, its token, and its second part.
    fn message(&self) -> (u16, Token, Vec<u8>) {
        let messages = self.messages();
        assert_eq!(messages.len(), 1, "{messages:?}");
        let request = Request::new(&messages[0]).unwrap();
        (request.kind, request.token(8).unwrap(), request.second.to_vec())
    }

    /// Gives a frame to the adapter, and returns the answer.
    ///
    /// - `frame`: the frame.
    fn hear(&self, frame: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(frame[..6], self.mac.0);
        let answer = RefCell::default();
        self.node.receive(frame, self.mac, &|data| {
            *answer.borrow_mut() = Some(data.to_vec());
            Ok(())
        });
        answer.into_inner()
    }

    /// Opens a connection, and returns the token for messages to the adapter.
    ///
    /// - `token`: the token for messages from the adapter.
    /// - `other`: the address of the other computer.
    fn open(&self, token: Token, other: MacAddress) -> Token {
        let second = [&[1, 0, 8], &other.0[..], &[0; 34]].concat();
        let first = [&[0x60, 2, 0, 0, 0, 1], &token[..]].concat();
        assert!(self.say(0x0C0A, &first, &second).is_none());
        let answer = self.messages().remove(0);
        // This is the complete answer, as Hyperion makes it.
        let end = [0, 0, 0, 0, 0, 0, 0x70, 0, 0, 0, 0, 0];
        assert_eq!(answer[..8], [0, 0x1C, 0xCC, 0x0A, 0, 3, 0x60, 1]);
        assert_eq!((&answer[8..12], &answer[12..24]), (&token[..], &end[..]));
        assert_eq!(answer[28..], [1, 0, 8, 0]);
        answer[24..28].try_into().unwrap()
    }

    /// Makes the second part of a message before the connection starts.
    ///
    /// - `to`: the address of the other computer.
    /// - `data`: the data for the other computer.
    fn introduction(&self, to: MacAddress, data: &[u8]) -> Vec<u8> {
        [&[1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0], &to.0[..], &self.mac.0, &[4, 4, 0], data].concat()
    }
}

/// The first part of a message with a token.
///
/// - `token`: the token.
fn with(token: Token) -> [u8; 9] {
    let [a, b, c, d] = token;
    [0x60, 2, a, b, c, d, 0, 0, 0]
}

#[test]
fn the_program_starts_the_adapter() {
    let program = Program::stopped(7);
    for (code, expected) in [
        (0x41, &[0, 0, 0, 2, 2, 0, 5, 5, 5, 5, 5, 5, 0, 0, 0x50, 0][..]),
        (0x44, &[0, 0, 0, 2, 1, 4, 0, 1, 5, 5, 6, 2, 0, 0, 0, 0, 7, 0]),
        (0x42, &[0, 0, 0, 2, 5, 5, 5, 5, 5, 5, 5, 5]),
        (0x07, &[0xFF, 0xFF, 0, 2, 5, 5, 5, 5, 5, 5, 5, 5]),
    ] {
        let mut command = [5; 20];
        command[..8].copy_from_slice(&[code, 0, 3, 4, 5, 5, 0, 0]);
        program.tell(Start::Single, &[(COMMAND, &command)]);
        assert_eq!(program.messages(), [[&[code, 0x80, 3, 4], expected].concat()]);
    }

    for (kind, first, second) in [
        (
            0x0C99,
            "001800150C000",
            &[1, 2, 3, 0, 0, 3, 0, 0, 6, 2, 0, 0, 0, 0, 7, 0, 0, 5, 0xD5, 0, 0, 0][..],
        ),
        (0x0C0D, "002C", &[1, 2, 3, 0, 0, 0, 0, 0]),
        (0x0C0E, "0018", &[1, 2, 3, 0]),
        (0x0C98, "0018", &[1, 2, 3, 0]),
    ] {
        let length = usize::from_str_radix(&first[..4], 16).unwrap();
        assert!(program.say(kind, &[0; 20], &[1, 2, 3, 9, 9]).is_none());
        let answer = program.messages().remove(0);
        assert_eq!(usize::from(answer[1]), length);
        assert_eq!(answer[2..4], (kind | 0xC000).to_be_bytes());
        assert_eq!(&answer[length..], second, "{kind:04X}");
    }
}

#[test]
fn the_first_command_selects_the_format() {
    let program = Program::stopped(7);
    let read = |start| {
        let mut block = vec![3; 9];
        program.node.read(start, &mut block);
        block
    };
    let empty = [0, 0, 8, 0, 0, 0, 0, 0];
    assert_eq!((read(Start::Single).len(), read(Start::Control)), (0, empty.to_vec()));
    assert_eq!(read(Start::Sense), empty);
    program.say(0x0C0E, &[0; 14], &[1, 0, 1]);
    assert_eq!(read(Start::Control), empty);
    let block = read(Start::Sense);
    assert_eq!((block.len(), &block[..8]), (42, &[0, 34, 8, 0, 0, 0, 0, 0][..]));
    assert_eq!((&block[8..12], &block[40..]), (&[0, 32, 4, 0][..], &[0, 0][..]));
    assert_eq!(read(Start::Sense), empty);
}

#[test]
fn two_programs_exchange_data() {
    let (a, b) = (Program::new(1), Program::new(2));
    let (a_in, b_in) = ([0, 0, 1, 1], [0, 0, 2, 2]);
    let a_out = a.open(a_in, b.mac);

    // The first program looks for the other one, whose adapter answers alone.
    let first = [0x60, 4, 0x40, 0, 0, 0xDC, 0];
    let test = a.say(0x0C25, &first, &a.introduction(b.mac, &[9])).unwrap();
    assert_eq!((test.len(), &test[12..18]), (60, &[0, 3, 4, 4, 0xF3, 0][..]));
    let answer = b.hear(&test).unwrap();
    assert!(b.messages().is_empty() && a.hear(&answer).is_none());
    let (kind, token, second) = a.message();
    assert_eq!(
        (kind, token, &second[..12]),
        (0x4C25, ADAPTER, &[1, 0, 1, 0xC0, 0, 0, 0, 0, 0, 0, 0, 0][..])
    );
    assert_eq!(second[12..], [&a.mac.0[..], &b.mac.0, &[4, 5, 0xF3, 4]].concat());

    // The two programs exchange their identifications.
    let hello = a.say(0x0C22, &first, &a.introduction(b.mac, &[])).unwrap();
    assert!(b.hear(&hello).is_none());
    let (kind, _, second) = b.message();
    assert_eq!((kind, &second[..12]), (0x4C22, &[1, 0, 1, 0xC0, 0, 0, 0, 4, 8, 0, 0, 0][..]));
    assert_eq!(second[12..], [&b.mac.0[..], &a.mac.0, &[4, 4, 0xBF]].concat());
    let b_out = b.open(b_in, a.mac);
    assert_ne!(a_out, b_out);
    let hello = b.say(0x0C22, &first, &b.introduction(a.mac, b"XID3")).unwrap();
    assert!(a.hear(&hello).is_none());
    let (kind, _, second) = a.message();
    assert_eq!(
        (kind, second[2], second[7], &second[24..]),
        (0x4C22, 2, 8, &b"\x04\x05\xBFXID3"[..])
    );

    // The data link starts.
    let connect = a.say(0x0D00, &with(a_out), &[1, 0, 3, 0]).unwrap();
    assert!(b.hear(&connect).is_none());
    assert_eq!(b.message(), (0x4D00, b_in, [&[1, 0, 0], &b_out[..], &[0]].concat()));
    let accept = b.say(0x8D00, &with(b_out), &[1, 0, 0]).unwrap();
    assert!(a.hear(&accept).is_none());
    assert_eq!(a.message(), (0xCD00, a_in, vec![1, 0, 3]));

    // The numbers of the frames have 7 bits.
    for index in 0..300_u16 {
        let text = index.to_be_bytes().repeat(700);
        let second = [&[1, 0, 0, 0, 0], &text[..]].concat();
        let data = a.say(0x0D10, &with(a_out), &second).unwrap();
        let ready = b.hear(&data).unwrap();
        assert_eq!(ready[12..18], [0, 4, 4, 5, 1, ((index + 1) as u8 & 0x7F) << 1]);
        assert!(a.hear(&ready).is_none() && a.messages().is_empty());
        let [high, low] = (index + 1).to_be_bytes();
        let expected = [&[1, high, low, 0, 0], &b.mac.0[..4], &text].concat();
        assert_eq!(b.message(), (0x4D10, b_in, expected));
    }
    let data = b.say(0x0D10, &with(b_out), b"\x01\0\0\0\0odd").unwrap();
    assert_eq!(data[14..21], [4, 4, 0, 88, b'o', b'd', b'd']);
    a.hear(&data).unwrap();
    assert_eq!(a.message().2[1..3], [0, 5]);
    assert_eq!(a.calls.load(Ordering::Relaxed), 4);

    // A closed connection does not exist.
    a.say(0x0C0B, &[&with(a_out)[..], &[0; 2]].concat(), &[1, 0, 9, 0, 0, 0, 0]);
    assert_eq!(a.message(), (0xCC0B, a_in, vec![1, 0, 9]));
    assert!(a.say(0x0D10, &with(a_out), &[1, 0, 0, 0, 0]).is_none());
    let close = [&[0x60, 4, 0, 0, 0, 0], &b_in[..]].concat();
    b.say(0x0C0B, &close, &[1, 0, 9]);
    assert_eq!(b.message().0, 0xCC0B);
    assert!(a.hear(&data).is_none() && a.messages().is_empty());
}

#[test]
fn the_adapter_finds_lost_and_repeated_frames() {
    let program = Program::new(1);
    let other = MacAddress([2, 0, 0, 0, 0, 9]);
    program.open([1; 4], other);
    let hear = |control, is_poll| {
        let header = Llc { is_poll, ..Llc::command(control) };
        let answer = program.hear(&header.frame(program.mac, other, b"data"))?;
        Some(Llc::read(&answer).unwrap().0)
    };
    let data = |number| Control::Data { number, expected: 0 };
    let ready = |expected, is_poll| {
        let header = Llc { is_response: true, ..Llc::command(Control::Ready { expected }) };
        Some(Llc { is_poll, ..header })
    };
    assert_eq!(hear(data(0), false), ready(1, false));
    assert_eq!(program.messages().len(), 1);
    // The first frame arrives again, and the second one is lost.
    for number in [0, 2] {
        assert_eq!(hear(data(number), true), ready(1, true));
        assert!(program.messages().is_empty());
    }
    assert_eq!(hear(Control::Ready { expected: 0 }, false), None);
    assert_eq!(hear(Control::Ready { expected: 0 }, true), ready(1, true));
    assert_eq!(hear(Control::Flow, true), ready(1, true));

    // If the program does not read, the other computer must send its data again.
    let number = |count: usize| (count & 0x7F) as u8;
    let last = (1..).find(|&count| hear(data(number(count)), false).is_none()).unwrap();
    assert_eq!(program.messages().len(), last - 1);
    assert_eq!(hear(data(number(last)), false), ready(number(last + 1), false));
}

#[test]
fn a_different_computer_ends_the_connection() {
    let program = Program::new(1);
    let other = MacAddress([2, 0, 0, 0, 0, 9]);
    let token = program.open([1; 4], other);
    let end = Llc::command(Control::Unnumbered(code::DISCONNECT));
    assert!(program.hear(&end.frame(program.mac, other, &[])).is_none());
    assert_eq!(program.message(), (0x4C0B, [1; 4], vec![1, 0x40, 0]));
    let accept = program.say(0x8C0B, &with(token)[..6], &[1, 0, 0]).unwrap();
    assert_eq!(accept[14..17], [4, 5, 0x73]);
    assert!(program.hear(&end.frame(program.mac, other, &[])).is_none());
    assert!(program.messages().is_empty());
    program.node.reset();
    assert!(!program.node.receives());
}

#[test]
fn a_message_can_be_incorrect() {
    let program = Program::new(1);
    let write = |kind, data: &[u8]| {
        let mut block = vec![0; CONTROL];
        let mut frames = Vec::new();
        append(&mut frames, kind, 0, data);
        block.extend(frames);
        program.node.write(Start::Sense, &block, program.mac, &|_| Ok(()))
    };
    assert!(matches!(write(COMMAND, &[1, 2, 3]), Err(WriteError::Block(0))));
    assert!(matches!(write(1, &[0; 20]), Err(WriteError::Type(1))));
    for kind in [
        0x0D10_u16, 0x0D00, 0x8D00, 0x8C0B, 0x0C0A, 0x0C0B, 0x0C25, 0x0C22, 0x0C99, 0x0C0D, 0x0C0E,
        0x0C98,
    ] {
        let [high, low] = kind.to_be_bytes();
        for data in [&[0][..], &[0, 9, high, low, 0, 0], &[0, 7, high, low, 0, 1, 0, 0]] {
            let result = write(MESSAGE, data);
            assert!(matches!(result, Err(WriteError::Block(0))), "{kind:04X} {data:?}");
        }
    }
    // The adapter ignores a message with a different type.
    assert!(write(MESSAGE, &[0, 6, 1, 2, 0, 0]).is_ok());
    assert!(program.node.write(Start::Sense, &[1, 2], program.mac, &|_| Ok(())).is_ok());
    assert!(program.messages().is_empty());
}
