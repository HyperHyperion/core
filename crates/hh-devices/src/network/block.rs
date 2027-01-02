// SPDX-License-Identifier: QPL-1.0
// CTC_CTCI.C   (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright James A. Pierson, 2002-2009
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright Fritz Elfert, 2001-2009
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctc_ctci.c and ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The blocks of a channel-to-channel adapter that moves IP packets.
//!
//! A block starts with its length, which has two bytes. Each packet in the block has a header
//! with its length and its type. The number zero can be at the end of the block.

use std::fmt;

/// The length of the field at the start of a block.
const BLOCK_HEADER: usize = 2;
/// The length of the header of a packet.
const PACKET_HEADER: usize = 6;
/// The type of an IP packet, the same as on Ethernet.
const IP: u16 = 0x0800;
/// The number of bytes that a packet adds to a block, and the bytes of the first field.
pub const OVERHEAD: usize = BLOCK_HEADER + PACKET_HEADER;

/// The reason why a block is not correct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockError {
    /// The block is too short for its first field.
    NoHeader,
    /// The header of the packet at a position is not complete.
    IncompleteHeader(usize),
    /// The length of the packet at a position is not correct.
    Length(usize),
}

impl fmt::Display for BlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHeader => f.write_str("the block has no length field"),
            Self::IncompleteHeader(at) => {
                write!(f, "the header of the packet at position {at} is not complete")
            }
            Self::Length(at) => write!(f, "the length of the packet at position {at} is incorrect"),
        }
    }
}

/// Reads two bytes as a number. The caller makes sure that they exist.
///
/// - `block`: the block.
/// - `at`: the position.
fn number(block: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([block[at], block[at + 1]])
}

/// What the program sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents<'a> {
    /// Packets.
    Packets(Packets<'a>),
    /// A message of the VSE operating system: a name in the character set of the guest, and a
    /// number.
    Message(&'a [u8], u32),
    /// Nothing. Some operating systems send such a block to start the connection.
    Nothing,
}

/// Examines a block from the program.
///
/// - `block`: the block.
pub fn examine(block: &[u8]) -> Result<Contents<'_>, BlockError> {
    /// The length of a message.
    const MESSAGE: usize = 40;
    if block.len() < BLOCK_HEADER {
        return Err(BlockError::NoHeader);
    }
    let length = number(block, 0).into();
    if block.len() == MESSAGE && matches!(length, 0 | MESSAGE) && number(block, 4) != IP {
        let (text, command) = block[4..].split_at(MESSAGE - 8);
        let command = command.try_into().map_or(0, u32::from_be_bytes);
        return Ok(Contents::Message(text, command));
    }
    Ok(match length {
        0 => Contents::Nothing,
        _ => Contents::Packets(Packets { block, end: length, at: BLOCK_HEADER }),
    })
}

/// The packets in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packets<'a> {
    block: &'a [u8],
    /// The length in the first field of the block.
    end: usize,
    at: usize,
}

impl<'a> Iterator for Packets<'a> {
    type Item = Result<&'a [u8], BlockError>;

    /// Returns the next packet. After an error, there are no more packets.
    fn next(&mut self) -> Option<Self::Item> {
        let (at, end) = (self.at, self.end);
        if at >= end {
            return None;
        }
        self.at = end;
        let limit = end.min(self.block.len());
        if at + PACKET_HEADER > limit {
            // The program sent fewer bytes than the first field tells.
            let error = BlockError::IncompleteHeader(at);
            return if at == self.block.len() { None } else { Some(Err(error)) };
        }
        let length = usize::from(number(self.block, at));
        if length < PACKET_HEADER || at + length > limit {
            return Some(Err(BlockError::Length(at)));
        }
        self.at = at + length;
        Some(Ok(&self.block[at + PACKET_HEADER..self.at]))
    }
}

/// Adds a packet to a block, and changes the length of the block.
///
/// - `block`: the block. If it is empty, the function makes a new one.
/// - `packet`: the packet. The block must not become longer than 65535 bytes.
pub fn append(block: &mut Vec<u8>, packet: &[u8]) {
    if block.is_empty() {
        block.resize(BLOCK_HEADER, 0);
    }
    let short = |length: usize| u16::try_from(length).expect("the block is short").to_be_bytes();
    block.extend_from_slice(&short(PACKET_HEADER + packet.len()));
    block.extend_from_slice(&IP.to_be_bytes());
    block.extend_from_slice(&[0; 2]);
    block.extend_from_slice(packet);
    let length = short(block.len());
    block[..BLOCK_HEADER].copy_from_slice(&length);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the packets of a block.
    ///
    /// - `block`: the block.
    fn packets(block: &[u8]) -> Result<Vec<&[u8]>, BlockError> {
        match examine(block)? {
            Contents::Packets(packets) => packets.collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_block_has_many_packets() {
        let mut block = Vec::new();
        append(&mut block, b"one");
        append(&mut block, b"second");
        assert_eq!(block[..11], [0, 23, 0, 9, 8, 0, 0, 0, b'o', b'n', b'e']);
        assert_eq!(packets(&block).unwrap(), [b"one".as_slice(), b"second"]);
        // The end of the block is not important.
        block.extend([0, 0, 7]);
        assert_eq!(packets(&block).unwrap().len(), 2);
    }

    #[test]
    fn a_block_can_be_incorrect() {
        assert_eq!(examine(&[0]), Err(BlockError::NoHeader));
        assert_eq!(packets(&[0, 7, 0, 5, 8, 0, 0]), Err(BlockError::IncompleteHeader(2)));
        assert_eq!(packets(&[0, 8, 0, 5, 8, 0, 0, 0]), Err(BlockError::Length(2)));
        assert_eq!(packets(&[0, 9, 0, 7, 8, 0, 0, 0]), Err(BlockError::Length(2)));
    }

    #[test]
    fn some_blocks_have_no_packets() {
        assert_eq!(examine(&[0, 0, 1]), Ok(Contents::Nothing));
        let mut block = [0x40; 40];
        block[..2].copy_from_slice(&[0, 40]);
        block[36..].copy_from_slice(&[9, 1, 0, 1]);
        assert_eq!(examine(&block), Ok(Contents::Message(&[0x40; 32], 0x0901_0001)));
        block[2..6].copy_from_slice(&[0, 38, 8, 0]);
        assert!(matches!(examine(&block), Ok(Contents::Packets(_))));
    }
}
