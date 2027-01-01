// SPDX-License-Identifier: QPL-1.0
// CODEPAGE.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Translated to Rust from codepage.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The code pages, which convert text between the guest and the host.
//!
//! The guest uses EBCDIC, and the host uses an ASCII character set with one byte for each
//! character.

pub mod operand;
pub mod symbols;
mod tables;

use tables::CODE_PAGES;

/// A conversion table. The index is the character to convert.
pub type Table = [u8; 256];

/// The blank in the character set of the guest.
pub const GUEST_BLANK: u8 = 0x40;

/// A pair of tables for the character set of the host and that of the guest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodePage {
    /// The name, such as `819/1047`. The host is before the slash, and the guest is after it.
    pub name: &'static str,
    /// Converts from the host to the guest.
    pub to_guest: Table,
    /// Converts from the guest to the host.
    pub to_host: Table,
}

impl CodePage {
    /// Finds a code page that is part of the emulator.
    ///
    /// - `name`: the name. Lowercase and uppercase letters are the same.
    pub fn find(name: &str) -> Option<&'static Self> {
        Self::all().iter().find(|page| page.name.eq_ignore_ascii_case(name))
    }

    /// Returns the code pages that are part of the emulator. The first one is the default.
    pub fn all() -> &'static [Self] {
        CODE_PAGES
    }

    /// Converts text from the host to the guest, in the same buffer.
    ///
    /// - `text`: the characters.
    pub fn encode(&self, text: &mut [u8]) {
        convert(&self.to_guest, text);
    }

    /// Converts text from the guest to the host, in the same buffer.
    ///
    /// - `text`: the characters.
    pub fn decode(&self, text: &mut [u8]) {
        convert(&self.to_host, text);
    }
}

impl Default for &'static CodePage {
    fn default() -> Self {
        &CODE_PAGES[0]
    }
}

/// Converts text in the same buffer.
///
/// - `table`: the conversion table.
/// - `text`: the characters.
fn convert(table: &Table, text: &mut [u8]) {
    for character in text {
        *character = table[usize::from(*character)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_are_the_same_in_all_code_pages() {
        for page in CodePage::all() {
            let mut text = *b"HELLO hello 0189";
            page.encode(&mut text);
            let guest = [
                0xC8, 0xC5, 0xD3, 0xD3, 0xD6, 0x40, 0x88, 0x85, 0x93, 0x93, 0x96, 0x40, 0xF0, 0xF1,
                0xF8, 0xF9,
            ];
            assert_eq!(text, guest, "{}", page.name);
            page.decode(&mut text);
            assert_eq!(&text, b"HELLO hello 0189", "{}", page.name);
        }
    }

    #[test]
    fn a_name_can_have_lowercase_letters() {
        assert_eq!(CodePage::find("isoansi/037").map(|page| page.name), Some("ISOANSI/037"));
        assert_eq!(CodePage::find("none"), None);
        assert_eq!(<&CodePage>::default().name, "default");
    }
}
