// SPDX-License-Identifier: QPL-1.0
// CON1052.C    (c)Copyright Jan Jaeger, 2004-2012
//              (C) and others 2013-2023
// Translated to Rust from con1052c.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The console typewriters, which have a printer and a keyboard.
//!
//! [`WindowTypewriter`] is in the same window as the commands of the emulator. A
//! [`Terminal`](crate::terminal::Terminal) is a typewriter that has a connection through a
//! network.

use std::error::Error;
use std::fmt;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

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

/// Input from a console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A line of a typewriter in the character set of the guest, or a 3270 data stream.
    Data(Vec<u8>),
    /// The operator wants to interrupt the program.
    Break,
}

/// The console has no connection with the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineLost;

impl fmt::Display for LineLost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the console has no connection with the operator")
    }
}

impl Error for LineLost {}

/// A console with a printer and a keyboard.
pub trait Typewriter: Send + Sync {
    /// Returns true if the operator can use the typewriter.
    fn is_ready(&self) -> bool {
        true
    }

    /// Tells the typewriter that a channel program starts.
    fn begin_use(&self) {}

    /// Tells the typewriter that the channel program ended.
    fn end_use(&self) {}

    /// Prints text.
    ///
    /// - `text`: the text, in the character set of the guest.
    /// - `ends_line`: go to the next line after the text.
    fn print(&self, text: &mut [u8], ends_line: bool) -> Result<(), LineLost>;

    /// Makes the sound of the typewriter.
    fn ring(&self) -> Result<(), LineLost>;

    /// Starts to wait for input. The function tells the operator, if there is no input yet.
    fn ask(&self) -> Result<(), LineLost>;

    /// Waits for input. The result is `None` after the time.
    ///
    /// - `limit`: the longest time to wait.
    fn wait_for_input(&self, limit: Duration) -> Result<Option<Input>, LineLost>;
}

/// The state of the keyboard.
#[derive(Default)]
struct Keyboard {
    /// The last line that the operator typed, in the character set of the guest.
    line: Option<Vec<u8>>,
    /// The program waits for a line.
    is_wanted: bool,
}

/// A console typewriter in the window of the emulator.
pub struct WindowTypewriter {
    page: &'static CodePage,
    station: Box<dyn Station>,
    keyboard: Mutex<Keyboard>,
    /// A notification tells that there is a line.
    has_line: Condvar,
    /// Tell the operator when the program waits for a line.
    prompts: bool,
}

impl WindowTypewriter {
    /// Makes a typewriter.
    ///
    /// - `station`: the window of the operator.
    /// - `prompts`: tell the operator when the program waits for a line.
    /// - `page`: the character sets.
    pub fn new(station: Box<dyn Station>, prompts: bool, page: &'static CodePage) -> Self {
        let (keyboard, has_line) = (Mutex::default(), Condvar::new());
        Self { page, station, keyboard, has_line, prompts }
    }

    /// Locks the state of the keyboard.
    fn keyboard(&self) -> MutexGuard<'_, Keyboard> {
        self.keyboard.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut keyboard = self.keyboard();
        keyboard.line = Some(line);
        self.has_line.notify_all();
        !keyboard.is_wanted
    }
}

impl Typewriter for WindowTypewriter {
    fn end_use(&self) {
        self.keyboard().is_wanted = false;
    }

    fn print(&self, text: &mut [u8], _ends_line: bool) -> Result<(), LineLost> {
        // The messages of the emulator can come between two texts. Thus each text is a line.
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
        Ok(())
    }

    fn ring(&self) -> Result<(), LineLost> {
        self.station.ring();
        Ok(())
    }

    fn ask(&self) -> Result<(), LineLost> {
        let mut keyboard = self.keyboard();
        keyboard.is_wanted = true;
        let must_ask = keyboard.line.is_none() && self.prompts;
        drop(keyboard);
        if must_ask {
            self.station.ask();
        }
        Ok(())
    }

    fn wait_for_input(&self, limit: Duration) -> Result<Option<Input>, LineLost> {
        let (mut keyboard, _) = self
            .has_line
            .wait_timeout_while(self.keyboard(), limit, |keyboard| keyboard.line.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        let line = keyboard.line.take();
        keyboard.is_wanted &= line.is_none();
        Ok(line.map(Input::Data))
    }
}
