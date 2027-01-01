// SPDX-License-Identifier: QPL-1.0

//! Tests of the card reader and of the card punch.

use std::io::Write;
use std::net::TcpStream;

use hh_devices::Card;
use hh_devices::card_punch::{CardPunch, PunchFormat};
use hh_devices::card_reader::{CardFormat, CardReader, CardReaderError, CardReaderOptions};
use hh_devices::output::Output;
use hh_host::socket::{Flow, SocketServer};
use hh_text::CodePage;

use crate::{Folder, guest};

/// Makes a card in the character set of the guest, with blanks after the text.
///
/// - `text`: the text.
fn card(text: &str) -> Card {
    guest(&format!("{text:<80}")).try_into().unwrap()
}

/// Reads all cards until the first error.
///
/// - `reader`: the card reader.
fn read_all(reader: &mut CardReader) -> (Vec<Card>, CardReaderError) {
    let mut cards = Vec::new();
    loop {
        match reader.read() {
            Ok(card) => cards.push(card),
            Err(CardReaderError::Waiting) => {}
            Err(error) => return (cards, error),
        }
    }
}

#[test]
fn a_text_file_has_one_card_in_each_line() {
    let folder = Folder::new("text");
    let file = folder.file("deck", b"//JOB\r\nA\tB\n\nlast\x1Aignored");
    let mut reader = CardReader::new([file], CardReaderOptions::default(), Default::default());
    assert!(reader.is_loaded());
    let (cards, error) = read_all(&mut reader);
    assert_eq!(cards, ["//JOB", "A       B", "", "last"].map(card));
    assert_eq!(error, CardReaderError::Empty);
    assert!(!reader.is_loaded());
}

#[test]
fn a_long_line_is_an_error_or_loses_its_end() {
    let folder = Folder::new("long");
    let data = format!("{}x\nnext\n", "a".repeat(80));
    for truncates in [false, true] {
        let file = folder.file("deck", data.as_bytes());
        let options = CardReaderOptions { truncates, ..Default::default() };
        let mut reader = CardReader::new([file], options, Default::default());
        let expected =
            if truncates { Ok(card(&"a".repeat(80))) } else { Err(CardReaderError::TooLong) };
        assert_eq!(reader.read(), expected);
        assert_eq!(reader.read(), Ok(card("next")));
    }
}

#[test]
fn a_binary_file_has_cards_of_80_bytes() {
    let folder = Folder::new("binary");
    let mut data = card("first").to_vec();
    data.extend(guest("part"));
    for pads in [false, true] {
        let file = folder.file("deck", &data);
        let options = CardReaderOptions { pads, ..Default::default() };
        let (cards, _) = read_all(&mut CardReader::new([file], options, Default::default()));
        let mut last = [0; 80];
        last[..4].copy_from_slice(&guest("part"));
        let expected = if pads { vec![card("first"), last] } else { vec![card("first")] };
        assert_eq!(cards, expected);
    }
}

#[test]
fn the_reader_stops_after_each_file_or_joins_the_files() {
    let folder = Folder::new("files");
    for joins_files in [false, true] {
        // The files have different formats.
        let files = [folder.file("one", b"one\n"), folder.file("two", &card("two"))];
        let options = CardReaderOptions { joins_files, ..Default::default() };
        let mut reader = CardReader::new(files, options, Default::default());
        assert_eq!(reader.read(), Ok(card("one")));
        if !joins_files {
            assert_eq!(reader.read(), Err(CardReaderError::Empty));
            assert!(reader.is_loaded());
        }
        assert_eq!(reader.read(), Ok(card("two")));
        assert_eq!(reader.read(), Err(CardReaderError::Empty));
    }
}

#[test]
fn a_file_that_does_not_exist_is_an_error() {
    let missing = Folder::new("missing").path("deck");
    let mut reader = CardReader::new([missing], CardReaderOptions::default(), Default::default());
    assert_eq!(reader.read(), Err(CardReaderError::Failed));
    assert!(reader.is_loaded());
}

#[test]
fn a_socket_gives_cards_in_parts() {
    for format in [CardFormat::Detect, CardFormat::Binary] {
        let server = SocketServer::bind("127.0.0.1:0", Flow::FromClient, || true).unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", server.port().unwrap())).unwrap();
        client.set_nodelay(true).unwrap();
        let options = CardReaderOptions { format, ..Default::default() };
        let mut reader = CardReader::from_socket(server, options, Default::default());
        while !reader.is_loaded() {
            std::thread::yield_now();
        }
        let data = match format {
            CardFormat::Binary => card("a card").to_vec(),
            _ => b"a card\n".to_vec(),
        };
        client.write_all(&data[..5]).unwrap();
        assert_eq!(reader.read(), Err(CardReaderError::Waiting));
        client.write_all(&data[5..]).unwrap();
        drop(client);
        assert_eq!(read_all(&mut reader), (vec![card("a card")], CardReaderError::Empty));
        assert!(!reader.is_loaded());
    }
}

#[test]
fn a_punch_writes_binary_cards_or_text() {
    let folder = Folder::new("punch");
    let path = folder.path("cards");
    let text = |has_carriage_return| PunchFormat::Text { has_carriage_return };
    for (format, expected) in [
        (PunchFormat::Binary, [card("one"), card("")].concat()),
        (text(false), b"one\n\n".to_vec()),
        (text(true), b"one\r\n\r\n".to_vec()),
    ] {
        let output = Output::file(&path, false).unwrap();
        let mut punch = CardPunch::new(output, format, <&CodePage>::default());
        punch.punch(&guest("one  ")).unwrap();
        punch.punch(&[]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
    }
    // The punch can add cards to the old ones.
    let output = Output::file(&path, true).unwrap();
    CardPunch::new(output, text(false), Default::default()).punch(&guest("more")).unwrap();
    assert_eq!(folder.text("cards"), "one\r\n\r\nmore\n");
}
