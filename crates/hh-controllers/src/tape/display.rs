// SPDX-License-Identifier: QPL-1.0
// TAPEDEV.C    (C) Copyright Roger Bowler, 1999-2012
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapedev.c and tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The display of a cartridge drive, which shows eight characters to the operator.

use hh_text::CodePage;

/// The number of characters that the display shows.
const WIDTH: usize = 8;

/// The bits of the first byte of the command `LOAD DISPLAY`.
mod control {
    /// Three bits select the function.
    pub(super) const FUNCTION: u8 = 0xE0;
    /// Shows the two messages one after the other.
    pub(super) const ALTERNATE: u8 = 0x10;
    pub(super) const BLINK: u8 = 0x08;
    /// Shows the second message.
    pub(super) const SECOND: u8 = 0x04;
    /// The automatic loader does the function. Thus the operator has nothing to do.
    pub(super) const LOADER: u8 = 0x01;
}

/// The time until which the display shows a message of the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Until {
    /// The display shows the state of the drive.
    #[default]
    Now,
    Motion,
    Unload,
    Load,
    /// The display shows the first message until the drive is empty. Then it shows the second one
    /// until the drive has a tape.
    Exchange,
}

/// The display of a drive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Display {
    until: Until,
    messages: [String; 2],
    alternates: bool,
    blinks: bool,
    shows_second: bool,
    is_automatic: bool,
}

impl Display {
    /// Shows messages of the program.
    ///
    /// - `data`: the data of the command `LOAD DISPLAY`.
    /// - `is_loaded`: the drive has a tape.
    /// - `page`: the character sets of the host and of the guest.
    pub(super) fn load(&mut self, data: &[u8], is_loaded: bool, page: &CodePage) {
        let Some((&first, text)) = data.split_first() else { return };
        let function = first & control::FUNCTION;
        let until = match function {
            0x00 => Until::Motion,
            0x20 if is_loaded => Until::Unload,
            0x40 if !is_loaded => Until::Load,
            0xE0 if is_loaded => Until::Exchange,
            0xE0 => Until::Load,
            0x20 | 0x40 | 0x80 => Until::Now,
            // The program only examines the drive.
            _ => return,
        };
        let message = |position: usize| {
            let text = text.get(position..).unwrap_or_default();
            let mut text = text[..text.len().min(WIDTH)].to_vec();
            page.decode(&mut text);
            text.truncate(text.iter().position(|&byte| byte == 0).unwrap_or(WIDTH));
            String::from_utf8_lossy(&text).into_owned()
        };
        let is_automatic = first & control::LOADER != 0;
        // The automatic loader and the alternation control which message the display shows.
        let has_options = !(is_automatic && matches!(function, 0x40 | 0xE0));
        let alternates = has_options && first & control::ALTERNATE != 0;
        let is_set = |bit| has_options && !alternates && first & bit != 0;
        *self = Self {
            until,
            messages: [message(0), message(WIDTH)],
            alternates,
            blinks: is_set(control::BLINK),
            shows_second: is_set(control::SECOND)
                || (function == 0xE0 && (!is_loaded || is_automatic)),
            is_automatic,
        };
    }

    /// Removes the message that the program wants to show until the tape moves.
    pub(super) fn move_tape(&mut self) {
        if self.until == Until::Motion {
            self.until = Until::Now;
        }
    }

    /// Changes the message after the drive became empty.
    pub(super) fn unload(&mut self) {
        self.until = match self.until {
            Until::Exchange => {
                self.shows_second = true;
                Until::Load
            }
            Until::Load => Until::Load,
            _ => Until::Now,
        };
    }

    /// Removes the message after the drive got a tape.
    pub(super) fn mount(&mut self) {
        self.until = Until::Now;
    }

    /// Returns the message of the program. It is `None` if the display shows the state of the
    /// drive.
    pub(super) fn message(&self) -> Option<String> {
        if self.until == Until::Now {
            return None;
        }
        let [first, second] = &self.messages;
        let mut text = match (self.alternates, self.shows_second) {
            (true, _) => format!("\"{first}\" and \"{second}\""),
            (false, false) => format!("\"{first}\""),
            (false, true) => format!("\"{second}\""),
        };
        if self.blinks {
            text.push_str(" (blinks)");
        }
        if self.is_automatic {
            text.push_str(" (automatic loader)");
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows two messages on a display.
    ///
    /// - `display`: the display.
    /// - `first`: the first byte of the data.
    /// - `is_loaded`: the drive has a tape.
    fn load(display: &mut Display, first: u8, is_loaded: bool) -> Option<String> {
        let page = <&CodePage>::default();
        let mut text = b"KONE  S MTWO  S ".to_vec();
        page.encode(&mut text);
        display.load(&[&[first][..], &text].concat(), is_loaded, page);
        display.message()
    }

    #[test]
    fn a_message_stays_until_its_event() {
        let mut display = Display::default();
        assert_eq!(load(&mut display, 0x00, true).unwrap(), "\"KONE  S \"");
        display.move_tape();
        assert_eq!(display.message(), None);
        assert_eq!(load(&mut display, 0xE0, true).unwrap(), "\"KONE  S \"");
        display.move_tape();
        display.unload();
        assert_eq!(display.message().unwrap(), "\"MTWO  S \"");
        display.mount();
        assert_eq!(display.message(), None);
        // The operator already did this.
        assert_eq!(load(&mut display, 0x20, false), None);
        assert_eq!(load(&mut display, 0x40, true), None);
    }

    #[test]
    fn a_message_can_change_and_blink() {
        let mut display = Display::default();
        assert_eq!(load(&mut display, 0x0C, true).unwrap(), "\"MTWO  S \" (blinks)");
        assert_eq!(load(&mut display, 0x1C, true).unwrap(), "\"KONE  S \" and \"MTWO  S \"");
        // The command that only examines the drive does not change the display.
        assert_eq!(load(&mut display, 0x60, true).unwrap(), "\"KONE  S \" and \"MTWO  S \"");
        let automatic = load(&mut display, 0x59, false).unwrap();
        assert_eq!(automatic, "\"KONE  S \" (automatic loader)");
        assert_eq!(load(&mut display, 0x80, true), None);
    }
}
