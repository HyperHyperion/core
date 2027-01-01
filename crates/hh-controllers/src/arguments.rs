// SPDX-License-Identifier: QPL-1.0

//! The arguments of a device in the configuration.

use std::error::Error;
use std::fmt;
use std::io;

/// The reason why a device cannot be made from the configuration.
#[derive(Debug)]
pub enum ConfigurationError {
    /// No device type has this name.
    UnknownType(String),
    /// The configuration does not have a necessary argument. The text tells which one.
    Missing(&'static str),
    /// An argument is not correct.
    Argument {
        /// The position of the argument, from 1.
        position: usize,
        /// The argument.
        text: String,
        /// The reason.
        reason: String,
    },
    /// Two arguments cannot be used together.
    Conflict(&'static str, &'static str),
    /// The host cannot open a file, a socket or a program.
    Host {
        /// The name of the file, the socket or the program.
        name: String,
        /// The error of the host.
        error: io::Error,
    },
}

impl fmt::Display for ConfigurationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownType(name) => write!(f, "the device type {name:?} does not exist"),
            Self::Missing(what) => write!(f, "{what} is missing"),
            Self::Argument { position, text, reason } => {
                write!(f, "argument {position}, {text:?}, is not correct: {reason}")
            }
            Self::Conflict(first, second) => {
                write!(f, "the arguments {first:?} and {second:?} cannot be used together")
            }
            Self::Host { name, error } => write!(f, "the host cannot open {name:?}: {error}"),
        }
    }
}

impl Error for ConfigurationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Host { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// Makes the error for a file, a socket or a program that the host cannot open.
///
/// - `name`: the name.
pub(crate) fn host_error(name: &str) -> impl FnOnce(io::Error) -> ConfigurationError {
    |error| ConfigurationError::Host { name: name.to_owned(), error }
}

/// One argument of a device.
#[derive(Clone, Copy)]
pub(crate) struct Argument<'a> {
    position: usize,
    pub(crate) text: &'a str,
}

impl<'a> Argument<'a> {
    /// Returns the arguments of a device.
    ///
    /// - `arguments`: the text of the arguments.
    /// - `skip`: the number of arguments at the start that the result does not contain.
    pub(crate) fn all(arguments: &'a [String], skip: usize) -> impl Iterator<Item = Self> {
        (1..).zip(arguments).skip(skip).map(|(position, text)| Self { position, text })
    }

    /// Returns true if the argument is a word. Lowercase and uppercase letters are the same.
    ///
    /// - `word`: the word.
    pub(crate) fn is(self, word: &str) -> bool {
        self.text.eq_ignore_ascii_case(word)
    }

    /// Returns the value of an argument such as `lpp=66`. The result is `None` if the name is
    /// different.
    ///
    /// - `name`: the name, such as `lpp`.
    pub(crate) fn value(self, name: &str) -> Option<&'a str> {
        let (found, value) = self.text.split_once('=')?;
        found.eq_ignore_ascii_case(name).then_some(value)
    }

    /// Reads a number from a value.
    ///
    /// - `value`: the digits.
    /// - `is_correct`: returns true if the number is correct.
    pub(crate) fn number<N: std::str::FromStr + Copy>(
        self,
        value: &str,
        is_correct: impl FnOnce(N) -> bool,
    ) -> Result<N, ConfigurationError> {
        match value.parse() {
            Ok(number) if is_correct(number) => Ok(number),
            Ok(_) => Err(self.error("the number is not in the correct range")),
            Err(_) => Err(self.error("the value is not a number")),
        }
    }

    /// Makes the error for this argument.
    ///
    /// - `reason`: the reason.
    pub(crate) fn error(self, reason: impl Into<String>) -> ConfigurationError {
        let (position, text) = (self.position, self.text.to_owned());
        ConfigurationError::Argument { position, text, reason: reason.into() }
    }

    /// Makes the error for an argument that the device does not have.
    pub(crate) fn unknown(self) -> ConfigurationError {
        self.error("the device does not have this argument")
    }
}
