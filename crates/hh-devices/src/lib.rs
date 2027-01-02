// SPDX-License-Identifier: QPL-1.0

//! The devices, without their control units.
//!
//! A device knows its medium, such as the cards or the paper, and where the host keeps the
//! data. It knows nothing about channels and channel commands. The crate `hh-controllers`
//! connects the devices to the channels.

pub mod card_punch;
pub mod card_reader;
pub mod carriage;
pub mod communication;
mod compression;
pub mod disk;
pub mod network;
pub mod output;
pub mod printer;
pub mod tape;
pub mod terminal;
pub mod typewriter;

/// The number of columns in a card.
pub const CARD_COLUMNS: usize = 80;
/// The data of one card.
pub type Card = [u8; CARD_COLUMNS];

/// Returns the length of a line without the blanks at its end.
///
/// - `line`: the line, in the character set of the host.
fn text_length(line: &[u8]) -> usize {
    line.iter().rposition(|&character| character != b' ').map_or(0, |last| last + 1)
}
