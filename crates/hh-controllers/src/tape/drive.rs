// SPDX-License-Identifier: QPL-1.0
// TAPEDEV.C    (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from tapedev.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The mechanical side of a tape drive: the tape, the display and the automatic loader.

use std::collections::VecDeque;
use std::fs;
use std::path::Path;

use hh_devices::tape::{CHUNK_SIZES, Compression, ImageOptions, Tape, TapeError, TapeLength, open};
use hh_text::CodePage;

use super::display::Display;
use super::model::Model;
use crate::ConfigurationError;
use crate::arguments::{Argument, host_error};

/// The space before the end of the tape in which the program gets a warning.
const USUAL_MARGIN: u64 = 128 * 1024;

/// A tape that the operator wants to put into the drive.
#[derive(Clone, Debug)]
pub(super) struct Medium {
    /// The name of the file. It is `None` if the drive must be empty.
    file: Option<String>,
    options: ImageOptions,
    length: TapeLength,
}

impl Medium {
    /// Reads the arguments of a tape.
    ///
    /// - `arguments`: the name of the file and its options. The first argument is a star or is
    ///   absent if the drive must be empty.
    /// - `page`: the character sets of the host and of the guest.
    fn read(arguments: &[String], page: &'static CodePage) -> Result<Self, ConfigurationError> {
        let file = arguments.first().filter(|name| *name != "*" && !name.is_empty()).cloned();
        let mut options = ImageOptions { page, ..ImageOptions::default() };
        let mut length = TapeLength { margin: USUAL_MARGIN, ..TapeLength::default() };
        for argument in Argument::all(arguments, 1) {
            let (name, value) = match argument.text.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (argument.text, None),
            };
            // A switch is a number. Zero is off.
            let switch = |value| argument.number::<u32>(value, |_| true).map(|number| number != 0);
            match (name.to_ascii_lowercase().as_str(), value) {
                ("awstape", None) => {
                    options.compression = Some(Compression::None);
                    options.chunk_size = *CHUNK_SIZES.start();
                }
                ("idrc" | "compress", Some(value)) => {
                    // The format selects the method if the value is not zero.
                    options.compression = (!switch(value)?).then_some(Compression::None);
                }
                ("method", Some("1")) => options.compression = Some(Compression::Zlib),
                ("method", Some("2")) => options.compression = Some(Compression::Bzip2),
                ("level", Some(value)) => {
                    options.level = argument.number(value, |level| (1..=9).contains(&level))?;
                }
                ("chunksize", Some(value)) => {
                    options.chunk_size =
                        argument.number(value, |size| CHUNK_SIZES.contains(&size))?;
                }
                ("maxsize", Some(value)) => length.longest = size(argument, value)?,
                ("maxsizek", Some(value)) => {
                    length.longest = size(argument, &format!("{value}K"))?;
                }
                ("maxsizem", Some(value)) => {
                    length.longest = size(argument, &format!("{value}M"))?;
                }
                ("eotmargin", Some(value)) => length.margin = size(argument, value)?,
                ("strictsize", Some(value)) => length.is_strict = switch(value)?,
                ("readonly", Some(value)) => options.is_read_only = switch(value)?,
                ("ro" | "noring", None) => options.is_read_only = true,
                ("rw" | "ring", None) => options.is_read_only = false,
                // Hyperion also ignores the first one. The second one is always true.
                ("deonirq", Some(_)) | ("noautomount", None) => {}
                _ => return Err(argument.unknown()),
            }
        }
        Ok(Self { file, options, length })
    }

    /// Opens the file of the tape. The result is `None` if the drive must be empty.
    fn open(&self) -> Result<Option<Tape>, ConfigurationError> {
        let Some(name) = &self.file else { return Ok(None) };
        let image = open(Path::new(name), &self.options).map_err(host_error(name))?;
        Ok(Some(Tape::new(image, self.length)))
    }
}

/// Reads a size, which can have the unit `K`, `M`, `G` or `T`.
///
/// - `argument`: the argument that contains the size.
/// - `text`: the size.
fn size(argument: Argument<'_>, text: &str) -> Result<u64, ConfigurationError> {
    let shift = match text.chars().last().map(|unit| unit.to_ascii_uppercase()) {
        Some('K') => 10,
        Some('M') => 20,
        Some('G') => 30,
        Some('T') => 40,
        _ => 0,
    };
    let digits = if shift == 0 { text } else { &text[..text.len() - 1] };
    Ok(argument.number::<u64>(digits, |number| number <= u64::MAX >> shift)? << shift)
}

/// Divides a line of text into words. A word between quotation marks can contain blanks.
///
/// - `line`: the line.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut is_quoted) = (Vec::new(), None::<String>, false);
    for character in line.chars() {
        match character {
            '"' => {
                is_quoted = !is_quoted;
                word.get_or_insert_default();
            }
            _ if character.is_whitespace() && !is_quoted => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
}

/// Reads the list of an automatic loader. Each line has the arguments of a tape. The options in a
/// line that starts with a star are for all tapes.
///
/// - `text`: the list.
/// - `options`: the options in the configuration, which are also for all tapes.
/// - `page`: the character sets of the host and of the guest.
fn read_list(
    text: &str,
    options: &[String],
    page: &'static CodePage,
) -> Result<VecDeque<Medium>, ConfigurationError> {
    let mut common = options.to_vec();
    let mut tapes = Vec::new();
    for mut line in text.lines().map(words).filter(|line| !line.is_empty()) {
        if line[0] == "*" {
            common.extend(line.drain(1..));
        } else {
            tapes.push(line);
        }
    }
    let read = |mut tape: Vec<String>| {
        // The options of a tape replace the common options.
        tape.splice(1..1, common.iter().cloned());
        Medium::read(&tape, page)
    };
    tapes.into_iter().map(read).collect()
}

/// A tape drive.
pub(super) struct Drive {
    name: Option<String>,
    tape: Option<Tape>,
    /// The program protected the tape.
    is_protected_by_program: bool,
    /// The next tapes of the automatic loader.
    loader: Option<VecDeque<Medium>>,
    display: Option<Display>,
    /// The last error that the host reported.
    error: Option<String>,
}

impl Drive {
    /// Makes a drive, and puts the first tape into it.
    ///
    /// - `model`: the type of the drive.
    /// - `arguments`: the arguments in the configuration. If the first one starts with `@`, it is
    ///   the name of the list for the automatic loader.
    /// - `page`: the character sets of the host and of the guest.
    pub(super) fn new(
        model: &Model,
        arguments: &[String],
        page: &'static CodePage,
    ) -> Result<Self, ConfigurationError> {
        let mut drive = Self {
            name: None,
            tape: None,
            is_protected_by_program: false,
            loader: None,
            display: model.uses_cartridges().then(Display::default),
            error: None,
        };
        match arguments.split_first() {
            Some((list, options)) if list.starts_with('@') => {
                let name = &list[1..];
                let text = fs::read_to_string(name).map_err(host_error(name))?;
                drive.loader = Some(read_list(&text, options, page)?);
                drive.load_next()?;
            }
            _ => drive.mount(&Medium::read(arguments, page)?)?,
        }
        Ok(drive)
    }

    /// Puts a tape into the drive.
    ///
    /// - `medium`: the tape.
    fn mount(&mut self, medium: &Medium) -> Result<(), ConfigurationError> {
        self.tape = medium.open()?;
        self.name.clone_from(&medium.file);
        self.is_protected_by_program = false;
        self.error = None;
        if let Some(display) = self.display.as_mut().filter(|_| medium.file.is_some()) {
            display.mount();
        }
        Ok(())
    }

    /// Puts the next tape of the automatic loader into the drive. If a tape is not available, the
    /// loader continues with the one after it. The result is false if the loader has no more
    /// tapes. The error is the last one that occurred.
    pub(super) fn load_next(&mut self) -> Result<bool, ConfigurationError> {
        let mut result = Ok(false);
        while let Some(medium) = self.loader.as_mut().and_then(VecDeque::pop_front) {
            match self.mount(&medium) {
                Ok(()) => return Ok(true),
                Err(error) => {
                    self.error = Some(error.to_string());
                    result = Err(error);
                }
            }
        }
        result
    }

    /// Removes the tape from the drive.
    pub(super) fn unload(&mut self) {
        (self.tape, self.name) = (None, None);
        self.is_protected_by_program = false;
        if let Some(display) = &mut self.display {
            display.unload();
        }
    }

    /// Returns true if the configuration has an automatic loader for the drive.
    pub(super) fn has_loader(&self) -> bool {
        self.loader.is_some()
    }

    /// Returns the tape.
    pub(super) fn tape(&self) -> Option<&Tape> {
        self.tape.as_ref()
    }

    /// Returns the tape, to use it.
    pub(super) fn tape_mut(&mut self) -> Option<&mut Tape> {
        self.tape.as_mut()
    }

    /// Returns the display, if the drive has one.
    pub(super) fn display_mut(&mut self) -> Option<&mut Display> {
        self.display.as_mut()
    }

    /// Returns true if the program cannot write to the tape.
    pub(super) fn is_protected(&self) -> bool {
        self.is_protected_by_program
            || self.tape.as_ref().is_some_and(|tape| tape.image().is_read_only())
    }

    /// Protects the tape, or removes the protection.
    ///
    /// - `is_protected`: protect the tape.
    pub(super) fn protect(&mut self, is_protected: bool) {
        self.is_protected_by_program = is_protected;
    }

    /// Keeps the text of an error of the host for the operator.
    ///
    /// - `error`: the error.
    pub(super) fn report(&mut self, error: &TapeError) {
        if matches!(error, TapeError::Host(_) | TapeError::Damaged | TapeError::Incomplete) {
            self.error = Some(error.to_string());
        }
    }

    /// Returns a text with the tape, its position and the display.
    pub(super) fn describe(&self) -> String {
        let mut text = self.name.clone().unwrap_or_else(|| "*".to_owned());
        if let Some(tape) = &self.tape {
            let image = tape.image();
            text.push_str(&format!(" [{}]", image.format()));
            if self.is_protected() {
                text.push_str(" ro");
            }
            text.push_str(&format!(" [file {}, block {}]", tape.file(), tape.block()));
        }
        if let Some(loader) = &self.loader {
            text.push_str(&format!(" [{} more tapes]", loader.len()));
        }
        if let Some(message) = self.display.as_ref().and_then(Display::message) {
            text.push_str(&format!(" display: {message}"));
        }
        if let Some(error) = &self.error {
            text.push_str(&format!(" (error: {error})"));
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the arguments of a tape.
    ///
    /// - `line`: the arguments.
    fn read(line: &str) -> Result<Medium, ConfigurationError> {
        Medium::read(&words(line), <&CodePage>::default())
    }

    #[test]
    fn the_arguments_select_the_properties() {
        let medium = read("\"my tape.het\" METHOD=2 level=9 maxsize=10M eotmargin=5k ro").unwrap();
        assert_eq!(medium.file.as_deref(), Some("my tape.het"));
        assert_eq!(medium.options.compression, Some(Compression::Bzip2));
        assert_eq!((medium.options.level, medium.options.is_read_only), (9, true));
        assert_eq!((medium.length.longest, medium.length.margin), (10 << 20, 5 << 10));
        assert_eq!(read("* compress=0").unwrap().options.compression, Some(Compression::None));
        assert_eq!(read("a awstape").unwrap().options.chunk_size, 4096);
        assert!(read("").unwrap().file.is_none());
        for bad in ["a level=0", "a method=3", "a chunksize=100", "a maxsize=9Q", "a --no-erg"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_list_has_common_options() {
        let text = "* ro level=3\n\none.aws\ntwo.aws rw\n";
        let page = <&CodePage>::default();
        let tapes = read_list(text, &["maxsizeK=5".to_owned()], page).unwrap();
        let is_read_only: Vec<bool> = tapes.iter().map(|tape| tape.options.is_read_only).collect();
        assert_eq!(is_read_only, [true, false]);
        assert!(tapes.iter().all(|tape| tape.length.longest == 5120 && tape.options.level == 3));
    }
}
