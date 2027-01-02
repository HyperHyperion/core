// SPDX-License-Identifier: QPL-1.0
// VMFPLC2.C  (C) Copyright Ivan S. Warren 2010-2012
//            (C) Copyright "Fish" (David B. Trout), 2019
// Translated to Rust from vmfplc2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control file, which connects the files of CMS to files of the host.
//!
//! Each line describes one file: `[code page] name type mode F length contents file`, or
//! `[code page] name type mode V contents file`. The line `@TM` is for a tape mark.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;

use hh_text::CodePage;

use super::{BLANK, CmsFile, LENGTH_FIELD, MAXIMUM_RECORD, Records};
use crate::invalid;
use crate::layout::in_line;

/// The contents of a file of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// Data without records.
    Binary,
    /// Lines in the character set of the host.
    Text,
    /// Records of different lengths. Two bytes with the length come before each one.
    Structured,
}

/// The description of a file.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The name in CMS.
    pub name: String,
    /// The type in CMS.
    pub file_type: String,
    /// The letter of the disk in CMS, and a digit.
    pub mode: String,
    /// The number of bytes in each record. It is `None` if the records have different lengths.
    pub record_length: Option<usize>,
    /// The contents of the file of the host.
    pub content: Content,
    /// The name of the file of the host.
    pub path: PathBuf,
    page: &'static CodePage,
}

impl Entry {
    /// Returns true if the entry is for a file.
    ///
    /// - `file`: the file. Its mode can be different.
    pub fn is_for(&self, file: &CmsFile) -> bool {
        self.name == file.name
            && self.file_type == file.file_type
            && self.record_length.is_some() == file.records.is_fixed()
    }

    /// Reads the file of the host. Returns its records, and the number of lines that are longer
    /// than a record. Such a line loses its end.
    pub fn read(&self) -> io::Result<(Records, usize)> {
        let mut input = BufReader::new(File::open(&self.path)?);
        match (self.content, self.record_length) {
            (Content::Text, length) => self.read_text(&mut input, length),
            (_, Some(length)) => {
                let mut data = Vec::new();
                input.read_to_end(&mut data)?;
                Ok((Records::fixed(length, data), 0))
            }
            (content, None) => {
                let mut data = Vec::new();
                input.read_to_end(&mut data)?;
                Ok((read_variable(&data, content)?, 0))
            }
        }
    }

    /// Reads the lines of a text.
    ///
    /// - `input`: the text.
    /// - `length`: see [`Entry::record_length`].
    fn read_text(
        &self,
        input: &mut dyn BufRead,
        length: Option<usize>,
    ) -> io::Result<(Records, usize)> {
        let (mut line, mut fixed, mut truncated) = (Vec::new(), Vec::new(), 0);
        let mut variable = Records::variable();
        while read_line(input, &mut line)? {
            if let Some(length) = length {
                truncated += usize::from(line.len() > length);
                line.resize(length, b' ');
            } else if line.is_empty() {
                // CMS does not permit a record without data.
                line.push(b' ');
            }
            self.page.encode(&mut line);
            match length {
                Some(_) => fixed.extend(&line),
                None => variable.add(&line)?,
            }
        }
        let records = match length {
            Some(length) => Records::fixed(length, fixed),
            None => with_record(variable)?,
        };
        Ok((records, truncated))
    }

    /// Writes records to a file of the host.
    ///
    /// - `records`: the records.
    /// - `output`: the file.
    pub fn write(&self, records: &Records, output: &mut dyn Write) -> io::Result<()> {
        let mut line = Vec::new();
        records.read(&mut |record| match self.content {
            Content::Binary => output.write_all(record),
            Content::Structured => {
                // The length fits, because it came from a field with the same size.
                output.write_all(&(record.len() as u16).to_be_bytes())?;
                output.write_all(record)
            }
            Content::Text => {
                line.clear();
                line.extend(record);
                self.page.decode(&mut line);
                let end =
                    line.iter().rposition(|&letter| letter != b' ').map_or(0, |last| last + 1);
                output.write_all(&line[..end])?;
                output.write_all(b"\n")
            }
        })
    }
}

/// Reads a line without the characters at its end. The result is false at the end of the text.
///
/// - `input`: the text.
/// - `line`: gets the line.
pub(crate) fn read_line(input: &mut dyn BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    if input.read_until(b'\n', line)? == 0 {
        return Ok(false);
    }
    if line.pop_if(|last| *last == b'\n').is_some() {
        line.pop_if(|last| *last == b'\r');
    }
    Ok(true)
}

/// Makes records of different lengths from data that are not text.
///
/// - `data`: the data.
/// - `content`: the contents. Without records in the data, each record has the largest length.
fn read_variable(data: &[u8], content: Content) -> io::Result<Records> {
    let mut records = Records::variable();
    if content == Content::Binary {
        data.chunks(MAXIMUM_RECORD).try_for_each(|record| records.add(record))?;
        return with_record(records);
    }
    let incomplete = || invalid("the last record of the file is not complete");
    let mut rest = data;
    while !rest.is_empty() {
        let (field, data) = rest.split_at_checked(LENGTH_FIELD).ok_or_else(incomplete)?;
        let length = crate::half(field, 0).into();
        let (record, data) = data.split_at_checked(length).ok_or_else(incomplete)?;
        records.add(record)?;
        rest = data;
    }
    with_record(records)
}

/// Adds a record with a blank to an empty file, because CMS does not permit an empty file.
///
/// - `records`: the records.
fn with_record(mut records: Records) -> io::Result<Records> {
    if records.count() == 0 {
        records.add(&[BLANK])?;
    }
    Ok(records)
}

/// A line of a control file.
#[derive(Clone, Debug)]
pub enum Statement {
    /// Writes a tape mark.
    Mark,
    /// Describes a file.
    File(Entry),
}

/// A control file.
#[derive(Clone, Debug)]
pub struct Control {
    /// The lines without the comments.
    pub statements: Vec<Statement>,
}

impl Control {
    /// Reads a control file.
    ///
    /// - `text`: the contents.
    /// - `page`: the character sets for the lines without a code page.
    pub fn parse(text: &str, page: &'static CodePage) -> io::Result<Self> {
        let statements = (1..)
            .zip(text.lines())
            .filter_map(|(number, line)| {
                let statement = parse_line(line, page).transpose()?;
                Some(statement.map_err(|error| in_line(number, &error)))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self { statements })
    }

    /// Returns the descriptions of files.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.statements.iter().filter_map(|statement| match statement {
            Statement::File(entry) => Some(entry),
            Statement::Mark => None,
        })
    }
}

/// Reads a line. The result is `None` for a comment.
///
/// - `line`: the line.
/// - `page`: the character sets if the line has no code page.
fn parse_line(line: &str, page: &'static CodePage) -> io::Result<Option<Statement>> {
    let words = split_words(line);
    let mut words = words.into_iter().peekable();
    let is_comment = |word: &String| word.starts_with(['*', ';']);
    if words.peek().is_none_or(is_comment) {
        return Ok(None);
    }
    let page = match words.next_if(|word| word.contains('/')) {
        Some(name) => CodePage::find(&name)
            .ok_or_else(|| invalid(format!("the code page {name} does not exist")))?,
        None => page,
    };
    let mut next = |what| words.next().ok_or_else(|| invalid(format!("the {what} is missing")));
    let name = next("name")?.to_ascii_uppercase();
    if name == "@TM" {
        return Ok(Some(Statement::Mark));
    }
    let (file_type, mode) =
        (next("type")?.to_ascii_uppercase(), next("mode")?.to_ascii_uppercase());
    check_name("name", &name)?;
    check_name("type", &file_type)?;
    if !matches!(mode.as_bytes(), [b'A'..=b'Z'] | [b'A'..=b'Z', b'0'..=b'6']) {
        return Err(invalid(format!("the mode {mode} is not a letter and a digit from 0 to 6")));
    }
    let word = next("record format")?;
    let record_length = match find_word(&word, &[("FIXED", true), ("VARIABLE", false)]) {
        Some(true) => {
            let length = next("record length")?;
            let number = length.parse().ok().filter(|number| (1..=MAXIMUM_RECORD).contains(number));
            Some(number.ok_or_else(|| {
                invalid(format!("the record length {length} is not from 1 to {MAXIMUM_RECORD}"))
            })?)
        }
        Some(false) => None,
        None => return Err(invalid(format!("the record format {word} is not F or V"))),
    };
    let word = next("kind of the contents")?;
    /// The words for the contents.
    const CONTENTS: [(&str, Content); 4] = [
        ("BINARY", Content::Binary),
        ("TEXTUAL", Content::Text),
        ("TXT", Content::Text),
        ("STRUCTURED", Content::Structured),
    ];
    let content = find_word(&word, &CONTENTS)
        .ok_or_else(|| invalid(format!("the contents {word} are not B, T or S")))?;
    if content == Content::Structured && record_length.is_some() {
        return Err(invalid("a structured file must have the record format V"));
    }
    let path = next("file of the host")?.into();
    Ok(Some(Statement::File(Entry { name, file_type, mode, record_length, content, path, page })))
}

/// Finds the value of a word. The user can write only its first letters.
///
/// - `word`: the word.
/// - `known`: the complete words and their values.
fn find_word<T: Copy>(word: &str, known: &[(&str, T)]) -> Option<T> {
    let word = word.to_ascii_uppercase();
    known.iter().find(|(name, _)| !word.is_empty() && name.starts_with(&word)).map(|known| known.1)
}

/// Makes sure that CMS permits a name.
///
/// - `what`: the kind of the name for the error.
/// - `name`: the name.
fn check_name(what: &str, name: &str) -> io::Result<()> {
    /// The characters that a name can have, with the letters and the digits.
    const SPECIAL: &str = "$#@+-:_";
    let is_usual = |letter: char| letter.is_ascii_alphanumeric() || SPECIAL.contains(letter);
    if (1..=8).contains(&name.len()) && name.chars().all(is_usual) {
        return Ok(());
    }
    Err(invalid(format!("the {what} {name} does not have 1 to 8 letters, digits or {SPECIAL}")))
}

/// Divides a line into words. Blanks separate the words, but not in quotation marks. A word that
/// starts with `#` starts a comment.
///
/// - `line`: the line.
fn split_words(line: &str) -> Vec<String> {
    let (mut words, mut rest) = (Vec::new(), line.trim_start());
    while let Some(first) = rest.chars().next().filter(|&first| first != '#') {
        let (word, after) = if matches!(first, '"' | '\'') {
            rest[1..].split_once(first).unwrap_or((&rest[1..], ""))
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        words.push(word.to_owned());
        rest = after.trim_start();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_file_describes_files() {
        let text = "* comment\n\n; comment\n# comment\n\
            mytest assemble a1 Fixed 80 Text mytest.asm # the program\r\n\
            @tm\n\
            819/1047 profile xedit a v bin \"my files/profile.txt\"\n\
            a b z6 var struct 'c d'";
        let control = Control::parse(text, <&CodePage>::default()).unwrap();
        assert!(matches!(control.statements[1], Statement::Mark));
        let entries: Vec<_> = control.entries().collect();
        let [first, second, third] = entries[..] else { panic!("{entries:?}") };
        assert_eq!((first.name.as_str(), first.file_type.as_str()), ("MYTEST", "ASSEMBLE"));
        assert_eq!((first.mode.as_str(), first.record_length), ("A1", Some(80)));
        assert_eq!((first.content, first.path.to_str()), (Content::Text, Some("mytest.asm")));
        assert_eq!((second.content, second.record_length), (Content::Binary, None));
        assert_eq!(second.path.to_str(), Some("my files/profile.txt"));
        assert_eq!((third.content, third.path.to_str()), (Content::Structured, Some("c d")));
    }

    #[test]
    fn an_error_has_the_number_of_the_line() {
        for (text, message) in [
            ("a", "line 1: the type is missing"),
            ("\n1/2 a b c", "line 2: the code page 1/2 does not exist"),
            ("a! b c", "line 1: the name A! does not have 1 to 8 letters, digits or $#@+-:_"),
            ("a b 1", "line 1: the mode 1 is not a letter and a digit from 0 to 6"),
            ("a b c x", "line 1: the record format x is not F or V"),
            ("a b c f 0", "line 1: the record length 0 is not from 1 to 65535"),
            ("a b c v x", "line 1: the contents x are not B, T or S"),
            ("a b c f 80 s x", "line 1: a structured file must have the record format V"),
            ("a b c v t", "line 1: the file of the host is missing"),
        ] {
            let error = Control::parse(text, <&CodePage>::default()).unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }
}
