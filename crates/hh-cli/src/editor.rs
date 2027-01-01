// SPDX-License-Identifier: QPL-1.0

//! The line that the operator types.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The largest number of lines that the editor remembers.
const HISTORY: usize = 500;

/// The effect of a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// The line or the cursor can be different.
    Changed,
    /// The line is complete.
    Entered(String),
    /// The operator wants to leave the program.
    Leave,
}

/// An editor for one line, which remembers the lines before it.
#[derive(Default)]
pub struct Editor {
    line: Vec<char>,
    /// The position of the cursor in the line.
    cursor: usize,
    history: Vec<String>,
    /// The position in the history. After the last entry, it is the new line.
    position: usize,
}

impl Editor {
    /// Does the function of a key.
    ///
    /// - `key`: the key.
    pub fn press(&mut self, key: KeyEvent) -> Effect {
        // Windows gives Alt and Ctrl together for the right Alt key, which makes characters.
        let is_control =
            key.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT) == KeyModifiers::CONTROL;
        match key.code {
            KeyCode::Char(letter) if is_control => return self.control(letter),
            KeyCode::Char(letter) => {
                self.line.insert(self.cursor, letter);
                self.cursor += 1;
            }
            KeyCode::Enter => return Effect::Entered(self.enter()),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.line.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.line.len() => {
                self.line.remove(self.cursor);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.line.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.line.len(),
            KeyCode::Up if self.position > 0 => self.recall(self.position - 1),
            KeyCode::Down if self.position < self.history.len() => self.recall(self.position + 1),
            KeyCode::Esc => self.replace(""),
            _ => {}
        }
        Effect::Changed
    }

    /// Does the function of a letter with the control key.
    ///
    /// - `letter`: the letter.
    fn control(&mut self, letter: char) -> Effect {
        match letter.to_ascii_lowercase() {
            'c' => return Effect::Leave,
            'd' if self.line.is_empty() => return Effect::Leave,
            'a' => self.cursor = 0,
            'e' => self.cursor = self.line.len(),
            'k' => self.line.truncate(self.cursor),
            'u' => {
                self.line.drain(..self.cursor);
                self.cursor = 0;
            }
            _ => {}
        }
        Effect::Changed
    }

    /// Puts a text in the line at the cursor. Line ends and control characters become spaces.
    ///
    /// - `text`: the text.
    pub fn paste(&mut self, text: &str) {
        let letters = text.trim_end().chars().map(|c| if c.is_control() { ' ' } else { c });
        let old = self.line.len();
        self.line.splice(self.cursor..self.cursor, letters);
        self.cursor += self.line.len() - old;
    }

    /// Returns the line, and starts a new one.
    fn enter(&mut self) -> String {
        let line: String = self.line.iter().collect();
        if !line.trim().is_empty() && self.history.last() != Some(&line) {
            self.history.push(line.clone());
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        self.position = self.history.len();
        self.replace("");
        line
    }

    /// Shows a line from the history.
    ///
    /// - `position`: its position.
    fn recall(&mut self, position: usize) {
        self.position = position;
        let line = self.history.get(position).cloned().unwrap_or_default();
        self.replace(&line);
    }

    /// Replaces the line, and puts the cursor at its end.
    ///
    /// - `line`: the new line.
    fn replace(&mut self, line: &str) {
        self.line = line.chars().collect();
        self.cursor = self.line.len();
    }

    /// Returns the part of the line that the terminal can show, and the column of the cursor.
    ///
    /// - `width`: the number of columns. It must not be zero.
    pub fn view(&self, width: usize) -> (String, usize) {
        let first = (self.cursor + 1).saturating_sub(width);
        let text = self.line.iter().skip(first).take(width).collect();
        (text, self.cursor - first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types a text.
    ///
    /// - `editor`: the editor.
    /// - `text`: the text.
    fn type_text(editor: &mut Editor, text: &str) {
        for letter in text.chars() {
            assert_eq!(editor.press(KeyCode::Char(letter).into()), Effect::Changed);
        }
    }

    /// Presses some keys.
    ///
    /// - `editor`: the editor.
    /// - `keys`: the keys.
    fn press(editor: &mut Editor, keys: &[KeyCode]) {
        for &key in keys {
            assert_eq!(editor.press(key.into()), Effect::Changed);
        }
    }

    /// Presses Enter, and examines the line.
    ///
    /// - `editor`: the editor.
    /// - `line`: the correct line.
    fn enter(editor: &mut Editor, line: &str) {
        assert_eq!(editor.press(KeyCode::Enter.into()), Effect::Entered(line.to_owned()));
    }

    #[test]
    fn the_keys_change_the_line() {
        use KeyCode::{Backspace, Delete, End, Esc, Home, Left, Right};
        let mut editor = Editor::default();
        type_text(&mut editor, "xilp 15");
        press(&mut editor, &[Home, Delete, Right, Delete, End, Left, Left, Left, Left]);
        assert_eq!(editor.view(80), ("ip 15".to_owned(), 1));
        press(&mut editor, &[Right]);
        type_text(&mut editor, "l");
        press(&mut editor, &[End, Backspace, Right, Right]);
        editor.paste("90\r\n");
        enter(&mut editor, "ipl 190");
        type_text(&mut editor, "no");
        press(&mut editor, &[Esc, Backspace, Delete, Left]);
        enter(&mut editor, "");
    }

    #[test]
    fn the_editor_remembers_lines() {
        use KeyCode::{Down, Up};
        let mut editor = Editor::default();
        for line in ["one", "two", "two", " "] {
            type_text(&mut editor, line);
            enter(&mut editor, line);
        }
        press(&mut editor, &[Up, Up, Up]);
        enter(&mut editor, "one");
        press(&mut editor, &[Up, Up, Down, Down]);
        enter(&mut editor, "");
    }

    #[test]
    fn the_control_key_changes_the_function_of_a_letter() {
        let control = |letter| KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL);
        let mut editor = Editor::default();
        assert_eq!(editor.press(control('d')), Effect::Leave);
        type_text(&mut editor, "abcd");
        for letter in ['d', 'a', 'e'] {
            assert_eq!(editor.press(control(letter)), Effect::Changed);
        }
        press(&mut editor, &[KeyCode::Left, KeyCode::Left]);
        editor.press(control('u'));
        assert_eq!(editor.view(80), ("cd".to_owned(), 0));
        editor.press(control('k'));
        assert_eq!(editor.view(80), (String::new(), 0));
        assert_eq!(editor.press(control('c')), Effect::Leave);
    }

    #[test]
    fn a_long_line_moves_to_the_left() {
        let mut editor = Editor::default();
        type_text(&mut editor, "abcdef");
        assert_eq!(editor.view(4), ("def".to_owned(), 3));
        press(&mut editor, &[KeyCode::Home]);
        assert_eq!(editor.view(4), ("abcd".to_owned(), 0));
    }
}
