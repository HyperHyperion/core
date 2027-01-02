// SPDX-License-Identifier: QPL-1.0

//! The output of the program.

use std::io::{self, IsTerminal, Write, stdin, stdout};

use crossterm::cursor::MoveToColumn;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::style::{Color, Print, ResetColor, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType};
use crossterm::{execute, queue};

use crate::editor::Editor;

/// The text before the line of the operator.
const PROMPT: &str = "> ";

/// The type of a message. It selects the color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Message,
    /// The output of the program in the machine.
    Console,
    Error,
}

impl Style {
    /// Returns the color, or `None` for the usual color of the terminal.
    fn color(self) -> Option<Color> {
        match self {
            Self::Message => None,
            Self::Console => Some(Color::Green),
            Self::Error => Some(Color::Red),
        }
    }
}

/// The output of the program.
pub trait Screen {
    /// Writes one message.
    ///
    /// - `style`: the type of the message.
    /// - `text`: the message. It can have more than one line.
    fn show(&mut self, style: Style, text: &str) -> io::Result<()>;

    /// Shows the line of the operator again after a change.
    ///
    /// - `editor`: the line.
    fn show_line(&mut self, _editor: &Editor) -> io::Result<()> {
        Ok(())
    }

    /// Returns true if the operator cannot see the output anymore.
    fn is_lost(&self) -> bool {
        false
    }
}

/// Lines of text without control of the terminal.
pub struct Plain;

impl Screen for Plain {
    fn show(&mut self, _style: Style, text: &str) -> io::Result<()> {
        let mut output = stdout().lock();
        clean(text).try_for_each(|line| writeln!(output, "{line}"))?;
        output.flush()
    }
}

/// No output. A different program shows the messages.
pub struct Hidden;

impl Screen for Hidden {
    fn show(&mut self, _style: Style, _text: &str) -> io::Result<()> {
        Ok(())
    }
}

/// A terminal. The messages are above the line of the operator.
pub struct Terminal;

impl Terminal {
    /// Takes control of the terminal. The usual state comes back when this object ends.
    pub fn new() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let screen = Self;
        execute!(stdout(), EnableBracketedPaste)?;
        Ok(screen)
    }
}

impl Screen for Terminal {
    fn is_lost(&self) -> bool {
        !stdin().is_terminal()
    }

    fn show(&mut self, style: Style, text: &str) -> io::Result<()> {
        let mut output = stdout().lock();
        queue!(output, MoveToColumn(0), Clear(ClearType::CurrentLine))?;
        if let Some(color) = style.color() {
            queue!(output, SetForegroundColor(color))?;
        }
        for line in clean(text) {
            queue!(output, Print(line), Print("\r\n"))?;
        }
        queue!(output, ResetColor)
    }

    fn show_line(&mut self, editor: &Editor) -> io::Result<()> {
        // The last column stays empty, because some terminals start a new line after it.
        let columns = terminal::size().map_or(80, |(columns, _)| columns);
        let width = usize::from(columns).saturating_sub(PROMPT.len() + 1).max(1);
        let (line, cursor) = editor.view(width);
        let column = u16::try_from(PROMPT.len() + cursor).unwrap_or(u16::MAX);
        execute!(
            stdout(),
            MoveToColumn(0),
            Clear(ClearType::CurrentLine),
            Print(PROMPT),
            Print(line),
            MoveToColumn(column)
        )
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The program ends, and thus an error has no effect.
        let _ = execute!(
            stdout(),
            MoveToColumn(0),
            Clear(ClearType::CurrentLine),
            DisableBracketedPaste
        );
        let _ = terminal::disable_raw_mode();
    }
}

/// Returns the lines of a text without control characters. Thus a program in the machine cannot
/// send commands to the terminal of the host.
///
/// - `text`: the text.
fn clean(text: &str) -> impl Iterator<Item = String> {
    text.lines().map(|line| {
        let is_control = |c: char| c.is_control();
        line.trim_end().replace(is_control, " ")
    })
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn control_characters_do_not_go_to_the_terminal() {
        let lines: Vec<_> = clean("a\x1B[2J  \nb\u{9B}c\t.\r\n").collect();
        assert_eq!(lines, ["a [2J", "b c ."]);
    }
}
