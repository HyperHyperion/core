// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// CTCADPT.H    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Willem Konynenberg, 2000-2009
//              (C) Copyright Vic Cross, 2001-2009
//              (C) Copyright David B. Trout, 2002-2009
// Translated to Rust from ctc_lcs.c and ctcadpt.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The header of the data in an Ethernet frame for Systems Network Architecture (Logical Link
//! Control, type 2).

use crate::network::ethernet::{HEADER, MacAddress};

/// The service access point of Systems Network Architecture.
pub(super) const SNA: u8 = 0x04;
/// The bit of an address that does not belong to the number of the service access point.
const FLAG: u8 = 0x01;
/// The poll bit in the control byte of an unnumbered frame.
const POLL: u8 = 0x10;
/// The smallest length of an Ethernet frame.
const SHORTEST_FRAME: usize = 60;

/// The codes of the unnumbered frames, without the poll bit.
pub(super) mod code {
    /// Ends the connection.
    pub(in super::super) const DISCONNECT: u8 = 0x43;
    /// Accepts the last command.
    pub(in super::super) const ACCEPT: u8 = 0x63;
    /// Starts a connection.
    pub(in super::super) const CONNECT: u8 = 0x6F;
    /// Exchanges identifications.
    pub(in super::super) const IDENTIFY: u8 = 0xAF;
    /// Finds out if the other side exists.
    pub(in super::super) const TEST: u8 = 0xE3;
}

/// The type of a frame, with its sequence numbers. The numbers have 7 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    /// The frame contains data.
    Data {
        /// The number of this frame.
        number: u8,
        /// The number of the next frame that the sender expects.
        expected: u8,
    },
    /// The sender can receive data.
    Ready {
        /// The number of the next frame that the sender expects.
        expected: u8,
    },
    /// A different frame that controls the flow of the data.
    Flow,
    /// A frame without numbers, with its code.
    Unnumbered(u8),
}

/// The header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Llc {
    /// The service access point that receives the frame.
    pub(super) to: u8,
    /// The service access point that sends the frame.
    pub(super) from: u8,
    pub(super) is_response: bool,
    /// The sender of a command wants an answer, or the frame is that answer.
    pub(super) is_poll: bool,
    pub(super) control: Control,
}

impl Llc {
    /// Makes the header of a command between two service access points for Systems Network
    /// Architecture.
    ///
    /// - `control`: the type of the frame.
    pub(super) fn command(control: Control) -> Self {
        Self { to: SNA, from: SNA, is_response: false, is_poll: true, control }
    }

    /// Makes the header of the answer to this frame.
    ///
    /// - `control`: the type of the answer.
    pub(super) fn answer(self, control: Control) -> Self {
        Self { to: self.from, from: self.to, is_response: true, control, ..self }
    }

    /// Examines a frame, and returns its header and its information. The result is `None` if the
    /// frame has no such header.
    ///
    /// - `frame`: the Ethernet frame.
    pub(super) fn read(frame: &[u8]) -> Option<(Self, &[u8])> {
        let &[high, low] = frame.get(HEADER - 2..)?.first_chunk()?;
        // A frame with a type has no length. The type is always longer than the frame.
        let data = frame.get(HEADER..)?.get(..u16::from_be_bytes([high, low]).into())?;
        let (&[to, from, first], rest) = data.split_first_chunk()?;
        let header = |is_poll, control| Self {
            to: to & !FLAG,
            from: from & !FLAG,
            is_response: from & FLAG != 0,
            is_poll,
            control,
        };
        if first & 0b11 == 0b11 {
            return Some((header(first & POLL != 0, Control::Unnumbered(first & !POLL)), rest));
        }
        let (&second, rest) = rest.split_first()?;
        let expected = second >> 1;
        let control = match first {
            _ if first & 1 == 0 => Control::Data { number: first >> 1, expected },
            0x01 => Control::Ready { expected },
            _ => Control::Flow,
        };
        Some((header(second & 1 != 0, control), rest))
    }

    /// Makes an Ethernet frame.
    ///
    /// - `to`: the address of the receiver.
    /// - `from`: the address of the sender.
    /// - `information`: the data after the header. They must fit into a frame.
    pub(super) fn frame(self, to: MacAddress, from: MacAddress, information: &[u8]) -> Vec<u8> {
        let (first, second) = match self.control {
            Control::Data { number, expected } => (number << 1, Some(expected)),
            Control::Ready { expected } => (0x01, Some(expected)),
            Control::Flow => (0x05, Some(0)),
            Control::Unnumbered(code) => (code | if self.is_poll { POLL } else { 0 }, None),
        };
        let second = second.map(|expected| expected << 1 | u8::from(self.is_poll));
        let mut header = vec![self.to, self.from | u8::from(self.is_response), first];
        header.extend(second);
        let length = (header.len() + information.len()) as u16;
        let mut frame = [&to.0, &from.0, &length.to_be_bytes()[..], &header, information].concat();
        frame.resize(frame.len().max(SHORTEST_FRAME), 0);
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_contains_its_header() {
        let (to, from) = (MacAddress([1; 6]), MacAddress([2; 6]));
        for (control, bytes) in [
            (Control::Data { number: 0x7F, expected: 3 }, &[4, 5, 0xFE, 7][..]),
            (Control::Ready { expected: 0x7F }, &[4, 5, 1, 0xFF]),
            (Control::Unnumbered(code::CONNECT), &[4, 5, 0x7F]),
        ] {
            let header = Llc { is_response: true, ..Llc::command(control) };
            let frame = header.frame(to, from, b"data");
            assert_eq!((frame.len(), &frame[..12]), (60, &[[1; 6], [2; 6]].concat()[..]));
            assert_eq!(usize::from(frame[13]), bytes.len() + 4);
            assert_eq!(&frame[14..][..bytes.len()], bytes);
            assert_eq!(Llc::read(&frame), Some((header, &b"data"[..])));
        }
        assert_eq!(Llc::command(Control::Flow).frame(to, from, &[0; 100]).len(), 118);
    }

    #[test]
    fn other_frames_have_no_header() {
        let frame = |length: u16, data: &[u8]| {
            let frame = [&[0; 12], &length.to_be_bytes()[..], data].concat();
            Llc::read(&frame).is_some()
        };
        assert!(frame(3, &[4, 4, 0xE3]) && frame(4, &[4, 4, 1, 1]));
        assert!(!frame(2, &[4, 4, 0xE3]) && !frame(3, &[4, 4, 1, 1]) && !frame(4, &[4, 4, 1]));
        assert!(!frame(0x800, &[0x45; 50]) && Llc::read(&[0; 9]).is_none());
    }
}
