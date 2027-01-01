// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The data stream of the 3270 display terminals: the orders, and the positions on the screen.

/// The orders, which are between the characters of the data stream.
mod order {
    /// Goes to the next field.
    pub const PROGRAM_TAB: u8 = 0x05;
    /// The next character is from a different character set.
    pub const GRAPHIC_ESCAPE: u8 = 0x08;
    /// Goes to an address.
    pub const SET_ADDRESS: u8 = 0x11;
    /// Erases the unprotected fields until an address.
    pub const ERASE_TO_ADDRESS: u8 = 0x12;
    /// Puts the cursor at the current position.
    pub const INSERT_CURSOR: u8 = 0x13;
    /// Starts a field.
    pub const START_FIELD: u8 = 0x1D;
    /// Sets an attribute for the next characters.
    pub const SET_ATTRIBUTE: u8 = 0x28;
    /// Starts a field that has more than one attribute.
    pub const START_EXTENDED_FIELD: u8 = 0x29;
    /// Changes the attributes of a field.
    pub const MODIFY_FIELD: u8 = 0x2C;
    /// Writes the same character until an address.
    pub const REPEAT_TO_ADDRESS: u8 = 0x3C;
}

/// The data stream starts with this byte if it contains structured fields.
pub const STRUCTURED_FIELD: u8 = 0x88;
/// The number of bytes before the characters in the data of the terminal: the key that the
/// operator used, and the address of the cursor.
pub const HEADER: usize = 3;

/// The characters for the six bits of an address or an attribute.
const SIX_BITS: [u8; 64] = [
    0x40, 0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F,
    0x50, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0x5A, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F,
    0x60, 0x61, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F,
    0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F,
];

/// Makes the order that goes to a position.
///
/// - `position`: the position on the screen, from 0.
pub fn set_address(position: u16) -> [u8; 3] {
    // An address of 12 bits has six bits in each byte. All terminals have it.
    let [high, low] = if position < 0x1000 {
        [position >> 6, position & 0x3F].map(|bits| SIX_BITS[usize::from(bits)])
    } else {
        position.to_be_bytes()
    };
    [order::SET_ADDRESS, high, low]
}

/// Makes the order that starts a field.
///
/// - `attribute`: the attribute, of which the six bits on the right have a function.
pub(crate) fn start_field(attribute: u8) -> [u8; 2] {
    [order::START_FIELD, SIX_BITS[usize::from(attribute & 0x3F)]]
}

/// Returns true if an order goes to a position, and does not use the current one.
///
/// - `byte`: the order.
pub fn is_address_order(byte: u8) -> bool {
    matches!(byte, order::SET_ADDRESS | order::REPEAT_TO_ADDRESS | order::ERASE_TO_ADDRESS)
}

/// Goes through a data stream and finds the position of each part on the screen.
struct Walk<'a> {
    data: &'a [u8],
    offset: usize,
    position: u16,
}

impl Walk<'_> {
    /// Returns a byte, or zero after the end of the data.
    ///
    /// - `offset`: the distance from the current order.
    fn byte(&self, offset: usize) -> u8 {
        self.data.get(self.offset + offset).copied().unwrap_or(0)
    }

    /// Returns the position in the two bytes after the current order.
    fn address(&self) -> u16 {
        let (high, low) = (u16::from(self.byte(1)), u16::from(self.byte(2)));
        // The first two bits are zero if the address has 14 bits.
        if high & 0xC0 == 0 { high << 8 | low } else { (high & 0x3F) << 6 | low & 0x3F }
    }

    /// Goes to the next order or character.
    fn next(&mut self) {
        let following = self.position.wrapping_add(1);
        let (length, position) = match self.byte(0) {
            order::REPEAT_TO_ADDRESS => {
                let is_escape = self.byte(3) == order::GRAPHIC_ESCAPE;
                (if is_escape { 5 } else { 4 }, self.address())
            }
            // A count, and two bytes for each attribute.
            order::START_EXTENDED_FIELD | order::MODIFY_FIELD => {
                (2 + 2 * usize::from(self.byte(1)), following)
            }
            order::SET_ADDRESS | order::ERASE_TO_ADDRESS => (3, self.address()),
            order::SET_ATTRIBUTE => (3, self.position),
            order::INSERT_CURSOR | order::PROGRAM_TAB => (1, self.position),
            order::START_FIELD | order::GRAPHIC_ESCAPE => (2, following),
            _ => (1, following),
        };
        self.offset += length;
        self.position = position;
    }
}

/// Returns the position after a data stream.
///
/// - `position`: the position before the data stream.
/// - `data`: the orders and characters.
pub fn end_position(position: u16, data: &[u8]) -> u16 {
    let mut walk = Walk { data, offset: 0, position };
    while walk.offset < data.len() {
        walk.next();
    }
    walk.position
}

/// Returns the part of a data stream that starts at a position.
///
/// - `position`: the position.
/// - `data`: the orders and characters. They start at position 0.
pub fn from_position(position: u16, data: &[u8]) -> &[u8] {
    let mut walk = Walk { data, offset: 0, position: 0 };
    while walk.offset < data.len() && walk.position < position {
        walk.next();
    }
    &data[walk.offset.min(data.len())..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_two_forms() {
        assert_eq!(set_address(0), [0x11, 0x40, 0x40]);
        assert_eq!(set_address(80), [0x11, 0xC1, 0x50]);
        assert_eq!(set_address(4095), [0x11, 0x7F, 0x7F]);
        assert_eq!(set_address(4096), [0x11, 0x10, 0x00]);
        for position in 0..0x4000 {
            assert_eq!(end_position(7, &set_address(position)), position);
        }
    }

    #[test]
    fn orders_move_the_position() {
        for (data, position) in [
            (&[0xC1, 0xC2][..], 12),
            (&[0x1D, 0x60, 0xC1], 12),
            (&[0x29, 2, 0xC0, 0x60, 0x42, 0xF1, 0xC1], 12),
            (&[0x3C, 0x40, 0x50, 0x00, 0xC1], 17),
            (&[0x3C, 0x40, 0x50, 0x08, 0x85, 0xC1], 17),
            (&[0x12, 0x40, 0x50, 0xC1], 17),
            (&[0x28, 0x42, 0xF1, 0x13, 0x05, 0x08, 0x85], 11),
            // The order is not complete.
            (&[0x29], 11),
            (&[], 10),
        ] {
            assert_eq!(end_position(10, data), position, "{data:02X?}");
        }
    }

    #[test]
    fn a_program_can_read_from_a_position() {
        let data = [0x1D, 0x60, 0xC1, 0xC2, 0x11, 0xC1, 0x50, 0xC3];
        for (position, part) in [(0, &data[..]), (1, &data[2..]), (3, &data[4..]), (50, &data[7..])]
        {
            assert_eq!(from_position(position, &data), part);
        }
        assert!(from_position(1000, &data).is_empty());
        assert!(from_position(5, &[0x29]).is_empty());
    }
}
