// SPDX-License-Identifier: QPL-1.0
// CARDRDR.C    (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from cardrdr.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The card reader.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::PathBuf;
use std::sync::Arc;

use hh_host::socket::SocketServer;
use hh_text::{CodePage, GUEST_BLANK};

use crate::{CARD_COLUMNS, Card};

/// The character that ends a text file on some hosts.
const END_OF_TEXT: u8 = 0x1A;
/// The number of bytes that the reader examines to find the format of a file.
const SAMPLE: usize = 160;
/// The number of columns between two tab stops.
const TAB: usize = 8;

/// The format of the cards in a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardFormat {
    /// The reader examines the start of the file. This is not possible for a socket.
    #[default]
    Detect,
    /// Lines of text in the character set of the host.
    Text,
    /// Cards of 80 bytes in the character set of the guest.
    Binary,
}

/// The options of a card reader.
#[derive(Clone, Debug, Default)]
pub struct CardReaderOptions {
    /// The format of the cards.
    pub format: CardFormat,
    /// Ignore the characters after column 80 of a line. If this is false, a long line is an
    /// error.
    pub truncates: bool,
    /// Fill the last card with zeros if it is not complete. If this is false, the reader
    /// ignores the card.
    pub pads: bool,
    /// Read the files as one deck of cards. If this is false, the reader stops after each file.
    pub joins_files: bool,
}

/// The reason why there is no card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardReaderError {
    /// The reader has no more cards.
    Empty,
    /// The program on the other side of the socket did not send the next card yet. The device
    /// can try again immediately, because the function already waited for a short time.
    Waiting,
    /// A line has more than 80 characters.
    TooLong,
    /// The host could not read the data.
    Failed,
}

/// The place from which the cards come.
enum Hopper {
    /// The files that the reader did not open yet.
    Files(VecDeque<PathBuf>),
    /// Each connection is one deck.
    Socket(Arc<SocketServer>),
}

/// The data of a client, for a [`BufReader`].
struct SocketDeck(Arc<SocketServer>);

impl Read for SocketDeck {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.0.read(data)
    }
}

/// A deck of cards that the reader opened.
struct Deck {
    data: BufReader<Box<dyn Read + Send>>,
    is_text: bool,
    /// The next card. It is not complete while the reader waits for more data.
    card: Card,
    /// The number of columns in `card`. It is more than 80 for a line that is too long.
    length: usize,
    /// The reader found the character that ends a text file.
    has_ended: bool,
}

/// A card reader.
pub struct CardReader {
    hopper: Hopper,
    deck: Option<Deck>,
    options: CardReaderOptions,
    page: &'static CodePage,
}

impl CardReader {
    /// Makes a card reader that reads files.
    ///
    /// - `files`: the files, in their sequence.
    /// - `options`: the options.
    /// - `page`: the character sets.
    pub fn new(
        files: impl IntoIterator<Item = PathBuf>,
        options: CardReaderOptions,
        page: &'static CodePage,
    ) -> Self {
        let hopper = Hopper::Files(files.into_iter().collect());
        Self { hopper, deck: None, options, page }
    }

    /// Makes a card reader that reads the data of a socket.
    ///
    /// - `server`: the socket.
    /// - `options`: the options. The usual format is text.
    /// - `page`: the character sets.
    pub fn from_socket(
        server: SocketServer,
        options: CardReaderOptions,
        page: &'static CodePage,
    ) -> Self {
        Self { hopper: Hopper::Socket(Arc::new(server)), deck: None, options, page }
    }

    /// Returns true if the reader has a deck of cards.
    pub fn is_loaded(&self) -> bool {
        self.deck.is_some()
            || match &self.hopper {
                Hopper::Files(files) => !files.is_empty(),
                Hopper::Socket(server) => server.is_connected(),
            }
    }

    /// Opens the next deck, if the reader has no open deck.
    pub fn prepare(&mut self) -> Result<(), CardReaderError> {
        if self.deck.is_some() {
            return Ok(());
        }
        let (data, is_text): (Box<dyn Read + Send>, bool) = match &mut self.hopper {
            Hopper::Files(files) => {
                // A file that the host cannot open stays the next one.
                let path = files.front().ok_or(CardReaderError::Empty)?;
                let (file, is_text) =
                    open(path, self.options.format).map_err(|_| CardReaderError::Failed)?;
                files.pop_front();
                (Box::new(file), is_text)
            }
            Hopper::Socket(server) if server.is_connected() => {
                let data = Box::new(SocketDeck(Arc::clone(server)));
                (data, self.options.format != CardFormat::Binary)
            }
            Hopper::Socket(_) => return Err(CardReaderError::Empty),
        };
        self.deck = Some(Deck {
            data: BufReader::new(data),
            is_text,
            card: [0; CARD_COLUMNS],
            length: 0,
            has_ended: false,
        });
        Ok(())
    }

    /// Reads the next card, in the character set of the guest.
    pub fn read(&mut self) -> Result<Card, CardReaderError> {
        loop {
            self.prepare()?;
            let deck = self.deck.as_mut().ok_or(CardReaderError::Empty)?;
            let read = if deck.is_text {
                deck.read_line(self.options.truncates, self.page)
            } else {
                deck.read_binary(self.options.pads)
            };
            match read {
                Ok(Some(card)) => return Ok(card),
                Ok(None) => self.deck = None,
                Err(error) => return Err(error),
            }
            if !self.options.joins_files {
                return Err(CardReaderError::Empty);
            }
        }
    }
}

/// Opens a file, and finds its format.
///
/// - `path`: the path.
/// - `format`: the format that the user selected.
fn open(path: &PathBuf, format: CardFormat) -> io::Result<(File, bool)> {
    let mut file = File::open(path)?;
    let is_text = match format {
        CardFormat::Text => true,
        CardFormat::Binary => false,
        CardFormat::Detect => {
            let mut sample = Vec::with_capacity(SAMPLE);
            (&mut file).take(SAMPLE as u64).read_to_end(&mut sample)?;
            file.rewind()?;
            sample
                .iter()
                .take_while(|&&byte| byte != END_OF_TEXT)
                .all(|byte| matches!(byte, 0x20..=0x7F | b'\r' | b'\n' | b'\t'))
        }
    };
    Ok((file, is_text))
}

/// Returns the next data of a deck. They are empty at the end of the deck.
///
/// - `data`: the deck.
fn next_part(data: &mut impl BufRead) -> Result<&[u8], CardReaderError> {
    data.fill_buf().map_err(|error| match error.kind() {
        io::ErrorKind::WouldBlock => CardReaderError::Waiting,
        _ => CardReaderError::Failed,
    })
}

impl Deck {
    /// Returns the card, and prepares for the next one.
    fn take_card(&mut self) -> Card {
        self.length = 0;
        self.card
    }

    /// Reads a card of 80 bytes. The result is `None` at the end of the deck.
    ///
    /// - `pads`: see [`CardReaderOptions::pads`].
    fn read_binary(&mut self, pads: bool) -> Result<Option<Card>, CardReaderError> {
        while self.length < CARD_COLUMNS {
            let part = next_part(&mut self.data)?;
            let rest = &mut self.card[self.length..];
            if part.is_empty() {
                if !pads || self.length == 0 {
                    return Ok(None);
                }
                rest.fill(0);
                break;
            }
            let count = part.len().min(rest.len());
            rest[..count].copy_from_slice(&part[..count]);
            self.data.consume(count);
            self.length += count;
        }
        Ok(Some(self.take_card()))
    }

    /// Reads a line of text. The result is `None` at the end of the deck.
    ///
    /// - `truncates`: see [`CardReaderOptions::truncates`].
    /// - `page`: the character sets.
    fn read_line(
        &mut self,
        truncates: bool,
        page: &CodePage,
    ) -> Result<Option<Card>, CardReaderError> {
        loop {
            let next =
                if self.has_ended { None } else { next_part(&mut self.data)?.first().copied() };
            if self.length == 0 {
                self.card = [GUEST_BLANK; CARD_COLUMNS];
            }
            let Some(character) = next else {
                if self.length == 0 {
                    return Ok(None);
                }
                break;
            };
            self.data.consume(1);
            match character {
                END_OF_TEXT => self.has_ended = true,
                b'\n' => break,
                b'\r' => {}
                b'\t' if self.length < CARD_COLUMNS => {
                    self.length = (self.length / TAB + 1) * TAB;
                }
                b'\t' => {}
                _ => {
                    if let Some(column) = self.card.get_mut(self.length) {
                        *column = page.to_guest[usize::from(character)];
                    }
                    self.length += 1;
                }
            }
        }
        let is_too_long = self.length > CARD_COLUMNS && !truncates;
        let card = self.take_card();
        if is_too_long { Err(CardReaderError::TooLong) } else { Ok(Some(card)) }
    }
}
