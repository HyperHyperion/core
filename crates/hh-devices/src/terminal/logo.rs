// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// CNSLLOGO.H   (c)Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from console.c and cnsllogo.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The screen that a display terminal shows before a program uses it.

use std::str::FromStr;

use hh_text::{CodePage, symbols};

use super::data_stream::{set_address, start_field};

/// The command that erases the screen.
const ERASE_WRITE: u8 = 0xF5;
/// The control character that unlocks the keyboard.
const UNLOCK: u8 = 0x42;
/// The number of characters in a line.
const COLUMNS: u16 = 80;
/// The attribute of a field that the operator cannot change.
const PROTECTED: u8 = 0x20;
/// The attribute of a bright field.
const BRIGHT: u8 = 0x08;

/// The standard logo.
const STANDARD: &str = r#"@ALIGN NONE
@SBA 0,0
@SF P
HyperHyperion     :
@SF HP
$(VERSION)
@NL
@SF P
Host name         :
@SF HP
$(HOSTNAME)
@NL
@SF P
Host system       :
@SF HP
$(HOSTOS) $(HOSTOSREL) $(HOSTARCH)
@NL
@SF P
Processors        :
@SF HP
$(HOSTNUMCPUS)
@NL
@SF P
LPAR name         :
@SF HP
$(LPARNAME)
@NL
@SF P
Device number     :
@SF HP
$(CSS):$(CCUU)
@NL
@SF P
Subchannel        :
@SF HP
$(SUBCHAN)
@SF P
@SBA 8,0
@ALIGN LEFT
         The S/370, ESA/390 and z/Architecture emulator in Rust
           _    _                            _
          | |  | |                          (_)
          | |__| | _   _  _ __    ___  _ __  _   ___   _ __
          |  __  || | | || '_ \  / _ \| '__|| | / _ \ | '_ \
          | |  | || |_| || |_) ||  __/| |   | || (_) || | | |
          |_|  |_| \__, || .__/  \___||_|   |_| \___/ |_| |_|
                    __/ || |
                   |___/ |_|        x 2

                   My PC thinks it's a MAINFRAME!

          From Hercules, by Roger Bowler, Jan Jaeger, and others"#;

/// The position of a text in its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Alignment {
    /// The text is after the last one. The other values start a new line after each text.
    None,
    Left,
    Right,
    Center,
}

/// One line of a logo file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Statement {
    /// Goes to a line and a column.
    Position(u16, u16),
    /// Starts a field with an attribute.
    Field(u8),
    /// Goes to the start of the next line.
    NewLine,
    /// Sets the alignment of the next texts.
    Align(Alignment),
    /// Shows a text.
    Text(String),
}

impl FromStr for Statement {
    type Err = String;

    fn from_str(line: &str) -> Result<Self, String> {
        if !line.starts_with('@') {
            return Ok(Self::Text(line.to_owned()));
        }
        let mut words = line.split_ascii_whitespace();
        let (order, value) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let has_value = |name: &str| value.eq_ignore_ascii_case(name);
        match order.to_ascii_lowercase().as_str() {
            "@sba" => value
                .split_once(',')
                .and_then(|(line, column)| {
                    Some(Self::Position(line.parse().ok()?, column.parse().ok()?))
                })
                .ok_or_else(|| "@SBA must have a line and a column, such as 2,10".to_owned()),
            "@sf" => value
                .chars()
                .try_fold(PROTECTED, |attribute, letter| match letter.to_ascii_uppercase() {
                    'H' => Ok(attribute | BRIGHT),
                    'P' => Ok(attribute | PROTECTED),
                    'I' => Ok(attribute & !PROTECTED),
                    _ => Err(format!("{letter:?} is not an attribute for @SF")),
                })
                .map(Self::Field),
            "@nl" => Ok(Self::NewLine),
            "@align" if value.is_empty() || has_value("none") => Ok(Self::Align(Alignment::None)),
            "@align" if has_value("left") => Ok(Self::Align(Alignment::Left)),
            "@align" if has_value("right") => Ok(Self::Align(Alignment::Right)),
            "@align" if has_value("center") => Ok(Self::Align(Alignment::Center)),
            "@align" => Err(format!("{value:?} is not a value for @ALIGN")),
            _ => Err(format!("the order {order:?} does not exist")),
        }
    }
}

/// The logo of the display terminals. Make it from the text of a logo file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logo(Vec<Statement>);

impl Default for Logo {
    fn default() -> Self {
        STANDARD.parse().expect("the standard logo is correct")
    }
}

impl FromStr for Logo {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let statements = (1..).zip(text.lines()).map(|(number, line)| {
            line.parse().map_err(|error| format!("line {number} of the logo: {error}"))
        });
        statements.collect::<Result<_, _>>().map(Self)
    }
}

impl Logo {
    /// Makes the data stream that shows the logo.
    ///
    /// - `page`: the character sets.
    /// - `value`: returns the value of a symbol.
    pub(crate) fn screen(
        &self,
        page: &CodePage,
        value: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<u8> {
        let mut screen = vec![ERASE_WRITE, UNLOCK];
        let (mut line, mut column) = (0_u16, 0_u16);
        let (mut attribute, mut alignment) = (PROTECTED, Alignment::None);
        for statement in &self.0 {
            match statement {
                Statement::Position(new_line, new_column) => {
                    (line, column) = (*new_line, *new_column);
                }
                Statement::Field(new) => attribute = *new,
                Statement::NewLine => (line, column) = (line.wrapping_add(1), 0),
                Statement::Align(new) => alignment = *new,
                Statement::Text(text) => {
                    let mut text = single_bytes(&symbols::resolve(text, value));
                    page.encode(&mut text);
                    let length = text.len().min(COLUMNS.into()) as u16;
                    column = match alignment {
                        Alignment::None => column,
                        Alignment::Left => 0,
                        Alignment::Right => COLUMNS - length,
                        Alignment::Center => (COLUMNS - length) / 2,
                    };
                    let position = line.wrapping_mul(COLUMNS).wrapping_add(column) & 0x3FFF;
                    screen.extend(set_address(position));
                    screen.extend(start_field(attribute));
                    screen.extend(text);
                    if alignment == Alignment::None {
                        // The start of the field also uses a column.
                        column = column.wrapping_add(length + 1);
                    } else {
                        (line, column) = (line.wrapping_add(1), 0);
                    }
                }
            }
        }
        screen
    }
}

/// Converts a text to one byte for each character.
///
/// - `text`: the text.
fn single_bytes(text: &str) -> Vec<u8> {
    text.chars().map(|character| u8::try_from(character).unwrap_or(b'?')).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logo_has_orders_and_text() {
        let text = "@sba 1,2\n@sf hi\na$(N)\nb\n@nl\n@align right\n@sf\nc\n@align center\n\nd";
        let logo = text.parse::<Logo>().unwrap();
        let page = <&CodePage>::default();
        let screen = logo.screen(page, &|name| Some(name.to_lowercase()));
        let field = |position, attribute, text: &[u8]| {
            [&set_address(position)[..], &[0x1D, attribute], text].concat()
        };
        let expected = [
            vec![0xF5, 0x42],
            field(82, 0xC8, &[0x81, 0x95]),
            field(85, 0xC8, &[0x82]),
            field(239, 0x60, &[0x83]),
            field(280, 0x60, &[]),
            field(359, 0x60, &[0x84]),
        ];
        assert_eq!(screen, expected.concat());
    }

    #[test]
    fn errors_have_the_number_of_the_line() {
        for (text, error) in [
            ("a\n@sba 1", "line 2 of the logo: @SBA must have a line and a column, such as 2,10"),
            ("@sf x", "line 1 of the logo: 'x' is not an attribute for @SF"),
            ("@align top", "line 1 of the logo: \"top\" is not a value for @ALIGN"),
            ("@up", "line 1 of the logo: the order \"@up\" does not exist"),
        ] {
            assert_eq!(text.parse::<Logo>().unwrap_err(), error);
        }
    }

    #[test]
    fn the_standard_logo_is_not_too_large() {
        let texts =
            Logo::default().0.iter().filter(|line| matches!(line, Statement::Text(_))).count();
        // Seven lines have a name and a value, and the others start at line 8.
        assert!(8 + texts - 14 <= 24, "{texts}");
    }
}
