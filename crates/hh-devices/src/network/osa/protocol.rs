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

//! The sequence of messages before the data queues are active.
//!
//! The program first identifies itself on the two devices for messages. Then it starts a
//! connection for messages, and a connection for data. The last one selects the layer of the
//! network. After this, the program sends commands for the network.

use super::command::{self, Functions};
use super::message::{Builder, Function, Header, Kind, Message, START, Token, Unit, field};
use super::message::{bytes, half, store};
use super::{Card, Problem};
use crate::network::Layer;

/// The tokens of the card. They are `QET` and a number in EBCDIC.
const fn token(number: u8) -> Token {
    [0xD8, 0xC5, 0xE3, 0xF0 + number]
}

/// The answer to a block of the program.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    /// The card does not answer.
    Nothing,
    /// The card accepted the identification.
    Identification(Vec<u8>),
    /// The answer to a message.
    Message(Vec<u8>),
}

/// The state of the connections.
#[derive(Default)]
pub(super) struct Protocol {
    /// The token of the program.
    issuer: Token,
    /// The token that the program gave to the connection for messages.
    connection: Token,
    /// The token that the program gave to the connection for data.
    stream: Token,
    /// The number of the last message of the card.
    transport_sequence: u32,
    /// The number of the last message on the connection for messages.
    sequence: u32,
    functions: Functions,
}

impl Protocol {
    /// Examines a block of the program, and makes the answer.
    ///
    /// - `block`: the block.
    /// - `card`: the card.
    pub(super) fn answer(&mut self, block: &[u8], card: &dyn Card) -> Result<Answer, Problem> {
        /// The first bytes of an identification.
        const IDENTIFICATION: [u8; 4] = [0, 0, 0x80, 0];
        /// The first bytes of the last block.
        const END: [u8; 4] = [0, 0, 0xC0, 0];
        match bytes(block, 0).ok_or(Problem::TooShort)? {
            START => self.answer_message(&Message::new(block)?, card),
            IDENTIFICATION => self.identify(block),
            END => Ok(Answer::Nothing),
            other => Err(Problem::Block(u32::from_be_bytes(other))),
        }
    }

    /// Answers the identification of the program.
    ///
    /// - `block`: the identification.
    fn identify(&mut self, block: &[u8]) -> Result<Answer, Problem> {
        /// The types of the identification: for the device that writes, and for the one that
        /// reads.
        const WRITE: u16 = 0x1501;
        const READ: u16 = 0x1901;
        /// The shortest identification.
        const SHORTEST: usize = 0x16;
        if block.len() < SHORTEST {
            return Err(Problem::TooShort);
        }
        let port = block[0x0B] & 0x3F;
        match half(block, 0x08) {
            _ if port != 0 => return Err(Problem::Port(port)),
            Some(WRITE) => {
                self.issuer = bytes(block, 0x0C).ok_or(Problem::TooShort)?;
                self.functions = Functions::default();
            }
            Some(READ) => {}
            other => return Err(Problem::Identification(other.unwrap_or_default())),
        }
        let mut answer = block.to_vec();
        answer[0x08] = answer[0x08] & !0x03 | 0x02;
        // The program does not have to tell the name of the port.
        answer[0x0B] = 0xC0;
        store(&mut answer, 0x0C, &token(1));
        store(&mut answer, 0x10, &0x0201_u16.to_be_bytes());
        // The level of the microcode is `HRC1`.
        store(&mut answer, 0x12, &[0xC8, 0xD9, 0xC3, 0xF1]);
        Ok(Answer::Identification(answer))
    }

    /// Answers a message.
    ///
    /// - `message`: the message.
    /// - `card`: the card.
    fn answer_message(
        &mut self,
        message: &Message<'_>,
        card: &dyn Card,
    ) -> Result<Answer, Problem> {
        if message.kind == Kind::Network {
            // These numbers start again.
            (self.transport_sequence, self.sequence) = (0, 0);
            let mut contents = message.contents.to_vec();
            command::execute(&mut contents, &mut self.functions, card)?;
            return Ok(Answer::Message(message.answer(0, self.stream, &contents)));
        }
        let unit = Unit::new(message.contents)?;
        let (builder, header) = if message.kind == Kind::Connection {
            let Some(builder) = self.connect(&unit)? else { return Ok(Answer::Nothing) };
            let header = Header {
                protocol: Unit::UNKNOWN_PROTOCOL,
                token: self.issuer,
                ..Header::default()
            };
            (builder, header)
        } else {
            let Some(builder) = self.open_stream(&unit, card)? else { return Ok(Answer::Nothing) };
            self.sequence = self.sequence.wrapping_add(1);
            let header = Header {
                protocol: 0x02,
                sequence: self.sequence,
                acknowledged: message.sequence,
                token: self.connection,
            };
            (builder, header)
        };
        self.transport_sequence = self.transport_sequence.wrapping_add(1);
        Ok(Answer::Message(builder.finish(message.kind, self.transport_sequence, &header)))
    }

    /// Starts or ends the connection for messages. The result is `None` if the card does not
    /// answer.
    ///
    /// - `unit`: the unit of the program.
    fn connect(&mut self, unit: &Unit<'_>) -> Result<Option<Builder>, Problem> {
        Ok(Some(match unit.function {
            Function::Enable => {
                unit.field(field::PROTOCOL)?;
                unit.field(field::TIME)?;
                Builder::new(Function::Enable)
                    .protocol(Unit::UNKNOWN_PROTOCOL, token(2))
                    .field(field::TIME, &[0; 8])
            }
            Function::Setup => {
                self.connection = unit.token(field::CONNECTION)?;
                unit.field(field::REQUESTED)?;
                Builder::new(Function::Confirm)
                    .token(field::CONNECTION, self.connection)
                    .token(field::OWN_CONNECTION, token(3))
                    .field(field::ACCEPTED, &[0x40, 0, 0, 0])
            }
            Function::Takedown | Function::Disable => return Ok(None),
            other => return Err(Problem::Function(other as u8)),
        }))
    }

    /// Starts or ends the connection for data. The result is `None` if the card does not
    /// answer.
    ///
    /// - `unit`: the unit of the program.
    /// - `card`: the card.
    fn open_stream(
        &mut self,
        unit: &Unit<'_>,
        card: &dyn Card,
    ) -> Result<Option<Builder>, Problem> {
        Ok(Some(match unit.function {
            Function::Enable => {
                /// The protocol for IP packets. The other one is for Ethernet frames.
                const IP: u8 = 0x03;
                /// The positions of two values in the field with the properties of the network.
                const MTU: usize = 0x04;
                const TYPE: usize = 0x10;
                /// The shortest field with these properties in an answer.
                const SHORTEST: usize = 0x14;
                const FAST_ETHERNET: u8 = 1;
                let &[protocol, ..] = unit.field(field::PROTOCOL)? else {
                    return Err(Problem::TooShort);
                };
                let mut network = unit.field(field::NETWORK)?.to_vec();
                let layer = if protocol == IP { Layer::Ip } else { Layer::Ethernet };
                let mtu = card.open(layer).map_err(Problem::Host)?;
                network.resize(network.len().max(SHORTEST), 0);
                store(&mut network, MTU, &mtu.to_be_bytes());
                network[TYPE] = FAST_ETHERNET;
                Builder::new(Function::Enable)
                    .protocol(protocol, token(4))
                    .field(field::NETWORK, &network)
            }
            Function::Setup => {
                self.stream = unit.token(field::CONNECTION)?;
                let &[first, second, ..] = unit.field(field::REQUESTED)? else {
                    return Err(Problem::TooShort);
                };
                Builder::new(Function::Confirm)
                    .token(field::CONNECTION, self.stream)
                    .token(field::OWN_CONNECTION, token(5))
                    .field(field::ACCEPTED, &[first, second, 0, 0])
                    .field(field::DEVICE, unit.field(field::DEVICE)?)
            }
            Function::Activate => {
                Builder::new(Function::Activate).token(field::CONNECTION, self.stream)
            }
            Function::Takedown => return Ok(None),
            Function::Disable => {
                card.start(false);
                return Ok(None);
            }
            other @ Function::Confirm => return Err(Problem::Function(other as u8)),
        }))
    }
}
