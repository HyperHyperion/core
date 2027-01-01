// SPDX-License-Identifier: QPL-1.0
// CON1052.C    (c)Copyright Jan Jaeger, 2004-2012
//              (C) and others 2013-2023
// Translated to Rust from con1052c.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The console typewriter, which has a printer and a keyboard. The operator uses it in the same
//! window as the commands of the emulator.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hh_text::CodePage;

/// The longest line that the operator can type.
const LONGEST_LINE: usize = 150;

/// The window in which the operator uses the typewriter.
pub trait Station: Send + Sync {
    /// Shows a line.
    ///
    /// - `line`: the line, without control characters.
    fn show(&self, line: &str);

    /// Tells the operator that the program waits for a line.
    fn ask(&self);

    /// Makes a sound, or a message that replaces the sound.
    fn ring(&self);
}

/// The state of the keyboard.
#[derive(Default)]
struct Input {
    /// The last line that the operator typed, in the character set of the guest.
    line: Option<Vec<u8>>,
    /// The program waits for a line.
    is_wanted: bool,
}

/// A console typewriter.
pub struct Typewriter {
    page: &'static CodePage,
    station: Box<dyn Station>,
    input: Mutex<Input>,
    /// Tell the operator when the program waits for a line.
    prompts: bool,
}

impl Typewriter {
    /// Makes a typewriter.
    ///
    /// - `station`: the window of the operator.
    /// - `prompts`: tell the operator when the program waits for a line.
    /// - `page`: the character sets.
    pub fn new(station: Box<dyn Station>, prompts: bool, page: &'static CodePage) -> Self {
        Self { page, station, input: Mutex::default(), prompts }
    }

    /// Locks the state of the keyboard.
    fn input(&self) -> MutexGuard<'_, Input> {
        self.input.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives a line of the operator to the keyboard. It replaces a line that the program did not
    /// read. If the result is true, the program does not wait for the line. The device must then
    /// ask for attention.
    ///
    /// - `text`: the line.
    pub fn enter(&self, text: &str) -> bool {
        let mut line = text
            .chars()
            .take(LONGEST_LINE)
            .map(|character| if matches!(character, ' '..='~') { character as u8 } else { b' ' })
            .collect::<Vec<_>>();
        self.page.encode(&mut line);
        let mut input = self.input();
        input.line = Some(line);
        !input.is_wanted
    }

    /// Starts to wait for a line. The function tells the operator, if there is no line.
    pub fn begin_input(&self) {
        let mut input = self.input();
        input.is_wanted = true;
        let must_ask = input.line.is_none() && self.prompts;
        drop(input);
        if must_ask {
            self.station.ask();
        }
    }

    /// Returns the line of the operator, in the character set of the guest. It is `None` if the
    /// operator did not type a line.
    pub fn take_line(&self) -> Option<Vec<u8>> {
        self.input().line.take()
    }

    /// Ends the wait for a line.
    pub fn end_input(&self) {
        self.input().is_wanted = false;
    }

    /// Prints text. Each line of the text is a line in the window.
    ///
    /// - `text`: the text, in the character set of the guest.
    pub fn print(&self, text: &mut [u8]) {
        self.page.decode(text);
        let text = text
            .iter()
            .map(|&character| match character {
                b' '..=b'~' | b'\n' | b'\r' => char::from(character),
                _ => ' ',
            })
            .collect::<String>();
        for line in text.lines() {
            self.station.show(&line.replace('\r', ""));
        }
    }

    /// Makes the sound of the typewriter.
    pub fn ring(&self) {
        self.station.ring();
    }
}
