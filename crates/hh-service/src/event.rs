// SPDX-License-Identifier: QPL-1.0
// SERVICE.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// SERVICE.H    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from service.c and service.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The events that the operating system and the service processor exchange.

use hh_text::{CodePage, GUEST_BLANK};

use crate::SystemIdentity;
use crate::block::{Block, HEADER};
use crate::message::character;

/// The size of the header of an event: the length, the type, the flags and a reserved field.
pub(crate) const EVENT_HEADER: usize = 6;
/// The place of the type in the header of an event.
pub(crate) const KIND: usize = 2;
/// The place of the flags in the header of an event.
const FLAGS: usize = 3;
/// The flag that tells that the receiver used the event.
const IS_PROCESSED: u8 = 0x80;

/// The type of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EventKind(pub u8);

impl EventKind {
    /// A command of the operator.
    pub const COMMAND: Self = Self(0x01);
    /// A message of the operating system.
    pub const MESSAGE: Self = Self(0x02);
    /// The state of the machine changed.
    const STATE_CHANGE: Self = Self(0x08);
    /// An urgent command or an urgent message.
    pub const URGENT: Self = Self(0x09);
    /// The name of the operating system.
    pub const IDENTITY: Self = Self(0x0B);
    /// The operator requests that the system shuts down.
    pub const SHUTDOWN: Self = Self(0x1D);
    /// A command for the control program.
    const CONTROL_COMMAND: Self = Self(0x20);

    /// The types that the service processor accepts.
    pub const ACCEPTED: u32 = Self::MESSAGE.mask() | Self::URGENT.mask() | Self::IDENTITY.mask();
    /// The types that the service processor sends.
    pub const SENT: u32 = Self::COMMAND.mask()
        | Self::STATE_CHANGE.mask()
        | Self::URGENT.mask()
        | Self::SHUTDOWN.mask()
        | Self::CONTROL_COMMAND.mask();
    /// The types that an operating system accepts if it uses the console.
    pub const CONSOLE_INPUT: u32 =
        Self::COMMAND.mask() | Self::URGENT.mask() | Self::CONTROL_COMMAND.mask();
    /// The types that an operating system sends if it uses the console.
    pub const CONSOLE_OUTPUT: u32 = Self::MESSAGE.mask() | Self::URGENT.mask();

    /// Returns the bit for the type in an event mask.
    pub const fn mask(self) -> u32 {
        0x8000_0000 >> (self.0 - 1)
    }
}

/// Marks an event as used.
///
/// - `block`: the control block.
/// - `event`: the place of the event.
pub(crate) fn mark_processed(block: &mut Block, event: usize) {
    let flags = block.byte(event + FLAGS) | IS_PROCESSED;
    block.put(event + FLAGS, &[flags]);
}

/// Converts text to the character set of the guest. A character that the page does not have
/// becomes a question mark.
///
/// - `page`: the code page.
/// - `text`: the text.
pub(crate) fn encode(page: &CodePage, text: &str) -> Vec<u8> {
    let host = |character: char| u8::try_from(character).unwrap_or(b'?');
    let mut text: Vec<u8> = text.chars().map(host).collect();
    page.encode(&mut text);
    text
}

/// Makes a field of 8 characters in the character set of the guest.
///
/// - `page`: the code page.
/// - `text`: the text.
pub(crate) fn field(page: &CodePage, text: &str) -> [u8; 8] {
    let mut field = [GUEST_BLANK; 8];
    field.iter_mut().zip(encode(page, text)).for_each(|(old, new)| *old = new);
    field
}

/// Makes the data of an event for a command. It is a message unit of the network management
/// architecture, in which each part starts with its length and its type.
///
/// - `text`: the command, in the character set of the guest.
pub(crate) fn command(text: &[u8]) -> Vec<u8> {
    /// The routing information. All names of networks and programs are empty.
    #[rustfmt::skip]
    const ROUTING: [u8; 51] = [
        0x13, 0x10,
        0x00, 0x25, 0x13, 0x11,
        0x0E, 0x81, 0x03, 0x01, 0x00, 0x03, 0x02, 0x00, 0x06, 0x03, 0x00, 0x00, 0x00, 0x00,
        0x0E, 0x82, 0x03, 0x01, 0x00, 0x03, 0x02, 0x00, 0x06, 0x03, 0x00, 0x00, 0x00, 0x00,
        0x05, 0x90, 0x00, 0x00, 0x00,
        0x00, 0x0C, 0x15, 0x49, 0x08, 0x01, 0x03, 0x01, 0x00, 0x03, 0x02, 0x00,
    ];
    /// The request "operate" for the program "OCFA".
    #[rustfmt::skip]
    const REQUEST: [u8; 24] = [
        0x12, 0x12,
        0x00, 0x12, 0x15, 0x4D,
        0x0E, 0x06, 0x06, 0x10, 0x00, 0x03, 0x00, 0x00, 0x06, 0x60, 0xD6, 0xC3, 0xC6, 0xC1,
        0x00, 0x04, 0x80, 0x70,
    ];
    const TEXT_DATA: [u8; 2] = [0x13, 0x20];
    const SELF_DEFINING: u8 = 0x31;
    const TEXT: u8 = 0x30;

    /// Puts a length before a part. The length includes its own two bytes.
    fn with_length(part: &[u8]) -> Vec<u8> {
        [&(part.len() as u16 + 2).to_be_bytes(), part].concat()
    }
    let length = text.len() as u8 + 2;
    let text = [&TEXT_DATA[..], &[length + 2, SELF_DEFINING, length, TEXT], text].concat();
    let request = [&REQUEST[..], &with_length(&text)].concat();
    with_length(&[&ROUTING[..], &with_length(&request)].concat())
}

/// Makes the data of an event that requests a shutdown.
///
/// - `seconds`: the time that the system has.
pub(crate) fn shutdown(seconds: u16) -> Vec<u8> {
    /// The unit of the time.
    const SECONDS: u8 = 0;
    let [high, low] = seconds.to_be_bytes();
    vec![high, low, SECONDS]
}

/// Reads the names of the operating system. The result is `None` if the block is too short.
///
/// - `block`: the control block. The event is at its start.
/// - `page`: the code page.
pub(crate) fn identity(block: &mut Block, page: &CodePage) -> Option<SystemIdentity> {
    // The place of each field after the header of the event.
    const KIND: usize = 2;
    const NAME: usize = 18;
    const LEVEL: usize = 34;
    const GROUP: usize = 50;
    const DATA: usize = HEADER + EVENT_HEADER;
    let text = |offset| {
        let bytes = block.bytes(DATA + offset, 8)?;
        let text: String = bytes.iter().map(|&byte| character(page, byte)).collect();
        Some(text.trim_end().to_owned())
    };
    let level = block.bytes(DATA + LEVEL, 8)?.iter();
    let level = level.fold(0, |level, &byte| level << 8 | u64::from(byte));
    let identity =
        SystemIdentity { kind: text(KIND)?, name: text(NAME)?, group: text(GROUP)?, level };
    mark_processed(block, HEADER);
    Some(identity)
}
