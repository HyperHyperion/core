// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// MPC.C        (C) Copyright Jan Jaeger,  2010-2012
//              (C) Copyright Ian Shorter, 2011-2012
//              (C) Copyright Harold Grovesteen, 2011-2012
// MPC.H        (C) Copyright Jan Jaeger,  2010-2012
//              (C) Copyright Ian Shorter, 2011-2012
//              (C) Copyright Harold Grovesteen, 2011-2012
//              (C) and others 2013-2021
// Translated to Rust from qeth.c, mpc.c and mpc.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The messages that the program and the card exchange before the data queues are active.
//!
//! A message has these parts:
//!
//! - The transport header, with the length of the message and a sequence number.
//! - The request header, with the type of the message and the token of a connection.
//! - The data header, with the position and the length of the contents.
//! - The contents. They are a unit with fields, or a command for the network.
//!
//! IBM does not publish the format. Thus the names of the parts come from the function that
//! Hyperion and Linux found for them.

use super::Problem;

/// A number that identifies one side of a connection.
pub(super) type Token = [u8; 4];

/// The first bytes of a message.
pub(super) const START: [u8; 4] = [0x00, 0xE0, 0x00, 0x00];
/// The position of the sequence number in the transport header.
const SEQUENCE: usize = 0x04;
/// The position of the length of the message in the transport header.
const LENGTH: usize = 0x0C;
/// The position of a value in the transport header that the program expects.
const MARK: usize = 0x10;
/// The size of the transport header.
const TRANSPORT: usize = 0x14;
/// The size of the request header.
const REQUEST: usize = 0x1C;
/// The size of the data header.
const DATA: usize = 0x08;
/// The size of the header of a unit.
const UNIT: usize = 0x0C;
/// The size of the header of a field.
const FIELD: usize = 0x04;
/// The value before each token.
const IS_TOKEN: u8 = 0x05;

/// Returns some bytes of a message, or `None` if the message is too short.
///
/// - `data`: the message.
/// - `at`: the position of the bytes.
pub(super) fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

/// Returns a number with 2 bytes.
///
/// - `data`: the message.
/// - `at`: the position of the number.
pub(super) fn half(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_be_bytes)
}

/// Returns a number with 4 bytes.
///
/// - `data`: the message.
/// - `at`: the position of the number.
pub(super) fn word(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_be_bytes)
}

/// Stores bytes in a message that is sufficiently long.
///
/// - `data`: the message.
/// - `at`: the position of the bytes.
/// - `value`: the bytes.
pub(super) fn store(data: &mut [u8], at: usize, value: &[u8]) {
    data[at..][..value.len()].copy_from_slice(value);
}

/// Returns a length as a number with 3 bytes.
///
/// - `length`: the length.
fn short_length(length: usize) -> [u8; 3] {
    let [_, bytes @ ..] = (length as u32).to_be_bytes();
    bytes
}

/// The type of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The start and the end of the connection for messages.
    Connection = 0x81,
    /// The start and the end of the connection for data.
    Stream = 0x41,
    /// A command for the network.
    Network = 0xC1,
}

impl Kind {
    /// Finds the type.
    ///
    /// - `number`: the number in the request header.
    fn new(number: u8) -> Option<Self> {
        [Self::Connection, Self::Stream, Self::Network]
            .into_iter()
            .find(|kind| *kind as u8 == number)
    }
}

/// A message of the program.
pub(super) struct Message<'a> {
    data: &'a [u8],
    pub(super) kind: Kind,
    /// The sequence number in the request header.
    pub(super) sequence: [u8; 4],
    /// The position of the request header.
    request: usize,
    /// The position of the data header.
    header: usize,
    /// The position of the contents.
    start: usize,
    /// The contents.
    pub(super) contents: &'a [u8],
}

impl<'a> Message<'a> {
    /// Examines a message.
    ///
    /// - `data`: the message.
    pub(super) fn new(data: &'a [u8]) -> Result<Self, Problem> {
        Self::find(data).ok_or(Problem::TooShort)?
    }

    /// Finds the parts of a message. The result is `None` if the message is too short.
    ///
    /// - `data`: the message.
    fn find(data: &'a [u8]) -> Option<Result<Self, Problem>> {
        let request = word(data, 0x08)? as usize;
        let header = data.get(request..)?.first_chunk::<REQUEST>()?;
        let Some(kind) = Kind::new(header[4]) else {
            return Some(Err(Problem::Message(header[4])));
        };
        let sequence = bytes(header, 0x08)?;
        let position = request + usize::from(half(header, 0x10)?);
        let start = word(data, position + 4)? as usize;
        let length = word(data, position)? as usize & 0xFF_FFFF;
        let contents = data.get(start..)?.get(..length)?;
        // The answer to a command for the network uses the headers again.
        let is_usual = request >= TRANSPORT && position >= request + REQUEST;
        let is_usual = is_usual && start >= position + DATA;
        is_usual.then_some(Ok(Self {
            data,
            kind,
            sequence,
            request,
            header: position,
            start,
            contents,
        }))
    }

    /// Makes an answer with the same headers.
    ///
    /// - `sequence`: the sequence number of the answer.
    /// - `token`: the token of the connection.
    /// - `contents`: the contents of the answer.
    pub(super) fn answer(&self, sequence: u32, token: Token, contents: &[u8]) -> Vec<u8> {
        let mut answer = [&self.data[..self.start], contents].concat();
        complete_transport(&mut answer, sequence);
        let length = contents.len();
        let header = &mut answer[self.request..];
        header[0x05] = Unit::UNKNOWN_PROTOCOL;
        store(header, 0x12, &(length as u16).to_be_bytes());
        store(header, 0x14, &short_length(length));
        store(header, 0x18, &token);
        store(&mut answer, self.header + 1, &short_length(length));
        answer
    }
}

/// Stores the values of the transport header that are different for each message of the card.
///
/// - `message`: the message, which starts with the transport header.
/// - `sequence`: the sequence number.
fn complete_transport(message: &mut [u8], sequence: u32) {
    let length = message.len() as u32;
    store(message, SEQUENCE, &sequence.to_be_bytes());
    store(message, LENGTH, &length.to_be_bytes());
    store(message, MARK, &0x0FFC_u16.to_be_bytes());
}

/// The function of a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Function {
    Enable = 0x02,
    Disable = 0x03,
    Setup = 0x04,
    Takedown = 0x05,
    Confirm = 0x06,
    Activate = 0x60,
}

impl Function {
    /// Finds the function.
    ///
    /// - `number`: the number in the header of the unit.
    fn new(number: u8) -> Option<Self> {
        [Self::Enable, Self::Disable, Self::Setup, Self::Takedown, Self::Confirm, Self::Activate]
            .into_iter()
            .find(|function| *function as u8 == number)
    }
}

/// The types of the fields in a unit.
pub(super) mod field {
    /// The protocol, and the token of the side that sends the unit.
    pub(crate) const PROTOCOL: u8 = 0x01;
    /// The time, or zeros.
    pub(crate) const TIME: u8 = 0x02;
    /// The token that the program gives to the connection.
    pub(crate) const CONNECTION: u8 = 0x04;
    /// The properties that the program requests.
    pub(crate) const REQUESTED: u8 = 0x06;
    /// The properties that the card accepts.
    pub(crate) const ACCEPTED: u8 = 0x07;
    /// The token that the card gives to the connection.
    pub(crate) const OWN_CONNECTION: u8 = 0x08;
    /// The properties of the network.
    pub(crate) const NETWORK: u8 = 0x0A;
    /// The device with the data queues.
    pub(crate) const DEVICE: u8 = 0x0B;
}

/// A unit in a message of the program.
pub(super) struct Unit<'a> {
    pub(super) function: Function,
    fields: &'a [u8],
}

impl<'a> Unit<'a> {
    /// The number of a protocol that is not known.
    pub(super) const UNKNOWN_PROTOCOL: u8 = 0x7E;

    /// Examines a unit.
    ///
    /// - `contents`: the contents of a message.
    pub(super) fn new(contents: &'a [u8]) -> Result<Self, Problem> {
        let header = contents.first_chunk::<UNIT>().ok_or(Problem::TooShort)?;
        let function = Function::new(header[3]).ok_or(Problem::Function(header[3]))?;
        let start = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let length = usize::from(u16::from_be_bytes([header[4], header[5]]));
        let fields = contents.get(start..).ok_or(Problem::TooShort)?;
        Ok(Self { function, fields: fields.get(..length).ok_or(Problem::TooShort)? })
    }

    /// Returns the data of a field.
    ///
    /// - `kind`: the type of the field. See [`field`].
    pub(super) fn field(&self, kind: u8) -> Result<&'a [u8], Problem> {
        let mut rest = self.fields;
        while let Some(&[high, low, _, found]) = rest.first_chunk::<FIELD>() {
            let length = usize::from(u16::from_be_bytes([high, low]));
            if length < FIELD || length > rest.len() {
                break;
            }
            if found == kind {
                return Ok(&rest[FIELD..length]);
            }
            rest = &rest[length..];
        }
        Err(Problem::NoField(kind))
    }

    /// Returns the token in a field that has only a token.
    ///
    /// - `kind`: the type of the field. See [`field`].
    pub(super) fn token(&self, kind: u8) -> Result<Token, Problem> {
        bytes(self.field(kind)?, 1).ok_or(Problem::TooShort)
    }
}

/// The properties of the request header of an answer.
#[derive(Default)]
pub(super) struct Header {
    /// The protocol.
    pub(super) protocol: u8,
    /// The number of this answer.
    pub(super) sequence: u32,
    /// The number of the message of the program.
    pub(super) acknowledged: [u8; 4],
    /// The token of the connection.
    pub(super) token: Token,
}

/// Makes a message of the card with one unit.
pub(super) struct Builder {
    class: u8,
    function: Function,
    fields: Vec<u8>,
}

impl Builder {
    /// Makes a unit without fields.
    ///
    /// - `function`: the function of the unit.
    pub(super) fn new(function: Function) -> Self {
        /// The classes of the units.
        const USUAL: u8 = 0x41;
        const ACTIVATE: u8 = 0x43;
        let class = if function == Function::Activate { ACTIVATE } else { USUAL };
        Self { class, function, fields: Vec::new() }
    }

    /// Adds a field.
    ///
    /// - `kind`: the type of the field. See [`field`].
    /// - `data`: the data of the field.
    pub(super) fn field(mut self, kind: u8, data: &[u8]) -> Self {
        /// The class of all fields.
        const CLASS: u8 = 0x04;
        let [high, low] = ((FIELD + data.len()) as u16).to_be_bytes();
        self.fields.extend([high, low, CLASS, kind]);
        self.fields.extend_from_slice(data);
        self
    }

    /// Adds a field that has only a token.
    ///
    /// - `kind`: the type of the field. See [`field`].
    /// - `token`: the token.
    pub(super) fn token(self, kind: u8, token: Token) -> Self {
        let [a, b, c, d] = token;
        self.field(kind, &[IS_TOKEN, a, b, c, d])
    }

    /// Adds the field with the protocol and a token.
    ///
    /// - `protocol`: the protocol.
    /// - `token`: the token.
    pub(super) fn protocol(self, protocol: u8, token: Token) -> Self {
        let [a, b, c, d] = token;
        self.field(field::PROTOCOL, &[protocol, 0x04, IS_TOKEN, a, b, c, d])
    }

    /// Makes the message.
    ///
    /// - `kind`: the type of the message.
    /// - `sequence`: the sequence number in the transport header.
    /// - `header`: the properties of the request header.
    pub(super) fn finish(self, kind: Kind, sequence: u32, header: &Header) -> Vec<u8> {
        const START_OF_UNIT: usize = TRANSPORT + REQUEST + DATA;
        let length = UNIT + self.fields.len();
        let mut message = vec![0; START_OF_UNIT + UNIT];
        message.extend_from_slice(&self.fields);

        store(&mut message, 0, &START);
        store(&mut message, 0x08, &(TRANSPORT as u32).to_be_bytes());
        store(&mut message, 0x12, &1_u16.to_be_bytes());
        complete_transport(&mut message, sequence);

        let request = &mut message[TRANSPORT..];
        (request[0x04], request[0x05]) = (kind as u8, header.protocol);
        store(request, 0x06, &1_u16.to_be_bytes());
        store(request, 0x08, &header.sequence.to_be_bytes());
        store(request, 0x0C, &header.acknowledged);
        store(request, 0x10, &(REQUEST as u16).to_be_bytes());
        store(request, 0x12, &(length as u16).to_be_bytes());
        store(request, 0x14, &short_length(length));
        request[0x17] = IS_TOKEN;
        store(request, 0x18, &header.token);

        let data = &mut request[REQUEST..];
        data[0] = 1;
        store(data, 1, &short_length(length));
        store(data, 4, &(START_OF_UNIT as u32).to_be_bytes());

        let unit = &mut data[DATA..];
        store(unit, 0, &(UNIT as u16).to_be_bytes());
        (unit[2], unit[3]) = (self.class, self.function as u8);
        store(unit, 4, &(self.fields.len() as u16).to_be_bytes());
        message
    }
}
