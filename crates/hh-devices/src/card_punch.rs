// SPDX-License-Identifier: QPL-1.0
// CARDPCH.C    (C) Copyright Roger Bowler, 1999-2010
// Translated to Rust from cardpch.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The card punch.

use hh_text::{CodePage, GUEST_BLANK};

use crate::output::{Output, OutputError};
use crate::{CARD_COLUMNS, text_length};

/// The format of the cards in the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PunchFormat {
    /// Cards of 80 bytes in the character set of the guest.
    #[default]
    Binary,
    /// Lines of text in the character set of the host.
    Text {
        /// Put a carriage return before the line feed.
        has_carriage_return: bool,
    },
}

/// A card punch.
pub struct CardPunch {
    output: Output,
    format: PunchFormat,
    page: &'static CodePage,
    /// The operator stopped the device.
    pub is_stopped: bool,
}

impl CardPunch {
    /// Makes a card punch.
    ///
    /// - `output`: the place for the cards.
    /// - `format`: the format of the cards.
    /// - `page`: the character sets.
    pub fn new(output: Output, format: PunchFormat, page: &'static CodePage) -> Self {
        Self { output, format, page, is_stopped: false }
    }

    /// Writes a card.
    ///
    /// - `columns`: the data, in the character set of the guest. The card is blank after them.
    pub fn punch(&mut self, columns: &[u8]) -> Result<(), OutputError> {
        let columns = &columns[..columns.len().min(CARD_COLUMNS)];
        let mut record = Vec::with_capacity(CARD_COLUMNS + 2);
        record.extend_from_slice(columns);
        match self.format {
            PunchFormat::Binary => record.resize(CARD_COLUMNS, GUEST_BLANK),
            PunchFormat::Text { has_carriage_return } => {
                self.page.decode(&mut record);
                record.truncate(text_length(&record));
                let end: &[u8] = if has_carriage_return { b"\r\n" } else { b"\n" };
                record.extend_from_slice(end);
            }
        }
        self.output.write(&record)
    }
}
