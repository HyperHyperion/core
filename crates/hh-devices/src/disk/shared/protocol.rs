// SPDX-License-Identifier: QPL-1.0
// SHARED.C     (c)Copyright Greg Smith, 2002-2012
// SHARED.H     (c)Copyright Greg Smith, 2002-2012
// Shared device support           (c)Copyright Greg Smith, 2002-2009
// Translated to Rust from shared.c and shared.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The messages between the emulators that use the same disk.
//!
//! The client sends a request, and the server sends a response. Both have a header of eight bytes
//! and some data. The data can be compressed.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hh_host::acceptor::{Stream, is_temporary};

use crate::compression::Compression;

/// The number of bytes in the header.
const HEADER_LENGTH: usize = 8;
/// The largest number of bytes in the data. The header has 16 bits for it.
const LONGEST_DATA: usize = 0xFFFF;
/// The smallest number of bytes that the program compresses.
const SHORTEST_COMPRESSED: usize = 512;
/// The data of a request or of a response are compressed.
const COMPRESSED: u8 = 0x10;

/// The version of the messages. Different versions cannot operate together.
pub(super) const VERSION: u8 = 0;
/// The release of the messages. The server of release 3 knows the serial number and the control
/// unit of a disk.
pub(super) const RELEASE: u8 = 3;

/// The codes of the requests.
pub(super) mod request {
    pub(in super::super) const CONNECT: u8 = 0xE0;
    pub(in super::super) const DISCONNECT: u8 = 0xE1;
    pub(in super::super) const START: u8 = 0xE2;
    pub(in super::super) const END: u8 = 0xE3;
    pub(in super::super) const RESUME: u8 = 0xE4;
    pub(in super::super) const SUSPEND: u8 = 0xE5;
    pub(in super::super) const RESERVE: u8 = 0xE6;
    pub(in super::super) const RELEASE: u8 = 0xE7;
    pub(in super::super) const READ: u8 = 0xE8;
    pub(in super::super) const WRITE: u8 = 0xE9;
    pub(in super::super) const SENSE: u8 = 0xEA;
    pub(in super::super) const QUERY: u8 = 0xEB;
    pub(in super::super) const COMPRESS: u8 = 0xEC;
}

/// The data that a client can ask for.
pub(super) mod query {
    pub(in super::super) const CHARACTERISTICS: u8 = 0x41;
    pub(in super::super) const IDENTIFIER: u8 = 0x42;
    pub(in super::super) const USED: u8 = 0x43;
    pub(in super::super) const SERIAL: u8 = 0x44;
    pub(in super::super) const CONTROL_UNIT: u8 = 0x45;
    pub(in super::super) const CYLINDERS: u8 = 0x48;
    pub(in super::super) const FIRST_BLOCK: u8 = 0x4C;
    pub(in super::super) const BLOCKS: u8 = 0x4D;
    pub(in super::super) const BLOCK_LENGTH: u8 = 0x4E;
}

/// The codes of the responses.
pub(super) mod response {
    pub(in super::super) const DONE: u8 = 0x00;
    /// The data contain the numbers of the tracks that other systems changed.
    pub(in super::super) const CHANGED: u8 = 0x08;
    /// A different system has the disk.
    pub(in super::super) const BUSY: u8 = 0x20;
    /// The server could not read or write the track.
    pub(in super::super) const TRACK_ERROR: u8 = 0x40;
    /// This bit is one in all codes below. The data contain a text.
    pub(in super::super) const ERROR: u8 = 0x80;
    pub(in super::super) const INVALID: u8 = 0xF0;
    pub(in super::super) const WRONG_VERSION: u8 = 0xF1;
    pub(in super::super) const NOT_CONNECTED: u8 = 0xF3;
    pub(in super::super) const TOO_MANY: u8 = 0xF4;
    pub(in super::super) const NOT_OWNER: u8 = 0xF6;
    pub(in super::super) const NO_DEVICE: u8 = 0xF7;
}

/// The header of a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Header {
    /// The code of the request or of the response.
    pub(super) code: u8,
    /// A parameter of the request, or the status of the device.
    pub(super) flag: u8,
    /// The number of the device on the server.
    pub(super) device: u16,
    /// The number of the client. It is zero before the client has one.
    pub(super) client: u16,
}

/// The side that receives a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Client,
    Server,
}

/// A connection between a client and a server.
pub(super) struct Connection {
    stream: Arc<dyn Stream>,
    side: Side,
    /// The data that arrived.
    input: Vec<u8>,
    /// The level of the compression for messages to the other side, from 1 to 9. It is `None` if
    /// this side does not compress.
    pub(super) level: Option<u32>,
}

impl Connection {
    /// Prepares a connection.
    ///
    /// - `stream`: the connection of the host.
    /// - `side`: the side of this program.
    pub(super) fn new(stream: Arc<dyn Stream>, side: Side) -> io::Result<Self> {
        // The other side waits for each message.
        stream.make_interactive()?;
        Ok(Self { stream, side, input: Vec::new(), level: None })
    }

    /// Sends a message.
    ///
    /// - `header`: the header.
    /// - `parameters`: the first part of the data, which is never compressed.
    /// - `data`: the other part of the data.
    pub(super) fn send(&self, header: Header, parameters: &[u8], data: &[u8]) -> io::Result<()> {
        let Header { mut code, mut flag, device, client } = header;
        let start = HEADER_LENGTH + parameters.len();
        let mut message = vec![0; start + data.len()];
        message[HEADER_LENGTH..start].copy_from_slice(parameters);
        let can_compress = match self.side {
            Side::Client => flag == 0,
            Side::Server => (code, flag) == (response::DONE, 0),
        };
        let level = self.level.filter(|_| can_compress && data.len() >= SHORTEST_COMPRESSED);
        let small = level
            .and_then(|level| Compression::Zlib.compress(data, &mut message[start..], Some(level)));
        if let Some(length) = small {
            code |= COMPRESSED;
            flag = Compression::Zlib.code() << 4 | parameters.len() as u8;
            message.truncate(start + length);
        } else {
            message[start..].copy_from_slice(data);
        }
        let length = u16::try_from(message.len() - HEADER_LENGTH)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the message is too long"))?;
        message[..2].copy_from_slice(&[code, flag]);
        for (field, value) in message[2..].chunks_mut(2).zip([device, length, client]) {
            field.copy_from_slice(&value.to_be_bytes());
        }
        self.stream.write_all(&message)
    }

    /// Receives a message: its header, and its data without the compression.
    ///
    /// - `limit`: the longest time to wait. Without it, the function waits until the connection
    ///   ends.
    pub(super) fn receive(&mut self, limit: Option<Duration>) -> io::Result<(Header, Vec<u8>)> {
        let begin = Instant::now();
        let mut part = [0; 16 << 10];
        loop {
            if let Some((&[code, flag, d0, d1, l0, l1, c0, c1], rest)) =
                self.input.split_first_chunk::<HEADER_LENGTH>()
            {
                let length = usize::from(u16::from_be_bytes([l0, l1]));
                if rest.len() >= length {
                    let (device, client) =
                        (u16::from_be_bytes([d0, d1]), u16::from_be_bytes([c0, c1]));
                    let header = Header { code, flag, device, client };
                    let result = self.expand(header, &rest[..length]);
                    self.input.drain(..HEADER_LENGTH + length);
                    return result;
                }
            }
            match self.stream.read(&mut part) {
                Ok(0) => return Err(io::ErrorKind::ConnectionAborted.into()),
                Ok(length) => self.input.extend_from_slice(&part[..length]),
                Err(error) if is_temporary(&error) => {
                    if limit.is_some_and(|limit| begin.elapsed() > limit) {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Removes the compression from a message.
    ///
    /// - `header`: the header of the message.
    /// - `data`: the data of the message.
    fn expand(&self, mut header: Header, data: &[u8]) -> io::Result<(Header, Vec<u8>)> {
        // The codes of some errors contain the same bit.
        let is_compressed = match self.side {
            Side::Client => header.code == COMPRESSED,
            Side::Server => header.code & COMPRESSED != 0,
        };
        if !is_compressed || data.is_empty() {
            return Ok((header, data.to_vec()));
        }
        let incorrect = || io::Error::new(io::ErrorKind::InvalidData, "the data are not correct");
        let method = Compression::from_code(header.flag >> 4 & 3).ok_or_else(incorrect)?;
        let start = usize::from(header.flag & 0x0F);
        let (parameters, small) = data.split_at_checked(start).ok_or_else(incorrect)?;
        let mut result = vec![0; LONGEST_DATA];
        result[..start].copy_from_slice(parameters);
        let length = method.expand(small, &mut result[start..]).ok_or_else(incorrect)?;
        result.truncate(start + length);
        (header.code, header.flag) = (header.code & !COMPRESSED, 0);
        Ok((header, result))
    }

    /// Returns the connection of the host.
    pub(super) fn stream(&self) -> &Arc<dyn Stream> {
        &self.stream
    }
}

/// Reads a number of four bytes.
///
/// - `data`: the data.
/// - `start`: the position of the number.
pub(super) fn word(data: &[u8], start: usize) -> Option<u32> {
    data.get(start..)?.first_chunk().map(|bytes| u32::from_be_bytes(*bytes))
}
