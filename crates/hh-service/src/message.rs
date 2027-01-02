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

//! The messages of the operating system.

use hh_text::CodePage;

use crate::block::{Block, HEADER, Response};
use crate::event::{EVENT_HEADER, mark_processed};

/// The size of the header of a message: its length, its type, a tag and a version.
const MESSAGE_HEADER: usize = 12;
/// The size of the header of a part of a message: its length and its type.
const PART_HEADER: usize = 4;
/// The type of a part that contains one line of text.
const LINE: u16 = 0x0004;
/// The size of the flags and the colors before the text of a line.
const ATTRIBUTES: usize = 6;
/// The flag of a line that only asks for a response.
const IS_PROMPT: u8 = 0x08;

/// Reads the lines of all messages in a control block.
///
/// - `block`: the control block.
/// - `show`: receives each line, in the character set of the guest.
pub(crate) fn receive(block: &mut Block, mut show: impl FnMut(&[u8])) -> Response {
    let mut event = HEADER;
    while event < block.len() {
        let end = event + usize::from(block.halfword(event));
        if end <= event || end > block.len() {
            return Response::LENGTH_ERROR;
        }
        let message = event + EVENT_HEADER;
        let message_end = message + usize::from(block.halfword(message));
        let mut part = message + MESSAGE_HEADER;
        while part < message_end {
            let length = usize::from(block.halfword(part));
            if length < PART_HEADER || part + length > end {
                return Response::LENGTH_ERROR;
            }
            let data = part + PART_HEADER;
            if block.halfword(part + 2) == LINE && block.byte(data) & IS_PROMPT == 0 {
                let text = (length - PART_HEADER)
                    .checked_sub(ATTRIBUTES)
                    .and_then(|length| block.bytes(data + ATTRIBUTES, length));
                let Some(text) = text else { return Response::LENGTH_ERROR };
                show(text);
            }
            part += length;
        }
        mark_processed(block, event);
        event = end;
    }
    Response::COMPLETE
}

/// The left bracket of code page 500, which Linux uses. In the usual pages, this is a character
/// that system messages do not contain.
const LINUX_BRACKET: u8 = 0x4A;
/// The character of the guest that replaces an unknown one.
const SUBSTITUTE: u8 = 0x3F;

/// Converts messages into text that a window can show.
///
/// Linux does not tell its code page, and it writes the control sequences of a terminal without
/// their first character. The first left bracket shows that the system is Linux.
#[derive(Default)]
pub(crate) struct Decoder {
    is_linux: bool,
    /// The last line showed the progress of a long function.
    hides_rest: bool,
}

impl Decoder {
    /// Returns the code page for the operating system.
    ///
    /// - `usual`: the code page if the system is not Linux.
    pub(crate) fn page(&self, usual: &'static CodePage) -> &'static CodePage {
        let linux = self.is_linux.then(|| CodePage::find("819/500")).flatten();
        linux.unwrap_or(usual)
    }

    /// Converts a line. The result is `None` if the operator must not see the line.
    ///
    /// - `line`: the line, in the character set of the guest.
    /// - `usual`: see [`Decoder::page`].
    pub(crate) fn decode(&mut self, line: &[u8], usual: &'static CodePage) -> Option<String> {
        self.is_linux |= line.contains(&LINUX_BRACKET);
        let page = self.page(usual);
        let text: String = line.iter().map(|&byte| character(page, byte)).collect();
        if !self.is_linux {
            return Some(text.trim_end().to_owned());
        }
        let text = remove_control_sequences(&text);
        // A long function of the start program writes `[ *** ]` and a text again and again.
        let is_progress = text
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .is_some_and(|(mark, _)| mark.contains('*'));
        let is_rest = !text.starts_with('[') && !text.starts_with("        ");
        let is_hidden = is_progress || self.hides_rest && is_rest;
        self.hides_rest = is_progress;
        (!is_hidden).then(|| text.trim_end().to_owned())
    }
}

/// Converts one character. The result is a character that a window can show.
///
/// - `page`: the code page.
/// - `byte`: the character of the guest.
pub(crate) fn character(page: &CodePage, byte: u8) -> char {
    match page.to_host[usize::from(byte)] {
        _ if byte == SUBSTITUTE => '_',
        visible @ b' '..=b'~' => visible.into(),
        // Only this character set of the host agrees with Unicode.
        visible @ 0xA1.. if page.name.starts_with("819/") => visible.into(),
        _ => ' ',
    }
}

/// Removes the control sequences of a terminal: `[`, digits and semicolons, and a letter. A
/// text such as `[12.5]` does not change.
///
/// - `text`: the text.
fn remove_control_sequences(text: &str) -> String {
    /// The letters of the sequences that programs use. They change colors, move the cursor,
    /// clear a part of the window or ask for its state.
    const FUNCTIONS: &str = "mnKJHABCDGhlr";
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        result.push_str(before);
        let parameters = after.find(|next: char| !matches!(next, '0'..='9' | ';' | '?'));
        let parameters = parameters.unwrap_or(after.len());
        let mut next = after[parameters..].chars();
        let is_sequence = next.next().is_some_and(|letter| FUNCTIONS.contains(letter))
            // Without parameters, a word in brackets also starts like this.
            && (parameters > 0 || !next.next().is_some_and(char::is_alphanumeric));
        if is_sequence {
            rest = &after[parameters + 1..];
        } else {
            result.push('[');
            rest = after;
        }
    }
    result + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::encode;

    #[test]
    fn linux_messages_lose_their_control_sequences() {
        let linux = CodePage::find("819/500").unwrap();
        let mut decoder = Decoder::default();
        let usual = <&CodePage>::default();
        for (line, text) in [
            ("[    0.000000] Linux version 6", Some("[    0.000000] Linux version 6")),
            ("[12345.678901] a [x] [Kern] [2]", Some("[12345.678901] a [x] [Kern] [2]")),
            ("[ [0;32m  OK  [0m] Started [0;1;39mX[0m.  ", Some("[   OK  ] Started X.")),
            ("[K[ [0;31m*[0m] Job (1s", None),
            (" / 2s)", None),
            ("next!", Some("next!")),
            ("~ # [6n", Some("~ #")),
            ("[ *** ] Job (2s)", None),
            ("         Starting Y", Some("         Starting Y")),
        ] {
            assert_eq!(decoder.decode(&encode(linux, line), usual).as_deref(), text, "{line}");
        }
        assert_eq!(decoder.page(usual).name, "819/500");
    }

    #[test]
    fn other_systems_use_the_usual_page() {
        let mut decoder = Decoder::default();
        let page = <&CodePage>::default();
        let text = decoder.decode(b"\xC9\xC5\xC1\xF1\x00\x3F\x40", page);
        assert_eq!(text.as_deref(), Some("IEA1 _"));
        assert_eq!(decoder.page(page).name, page.name);
    }
}
