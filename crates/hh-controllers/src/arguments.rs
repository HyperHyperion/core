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
    /// The machine has an incomplete group of devices of this type, which has other arguments.
    OtherGroup,
    /// The machine has an incomplete group of devices of this type, which needs a device with
    /// another number.
    NotInGroup(u16),
    /// A file of the configuration is not correct.
    File {
        /// The name of the file.
        name: String,
        /// The reason.
        reason: String,
    },
    /// A different emulator has the device, and it does not answer. It can be available later.
    Unreachable {
        /// The address of the device.
        name: String,
        /// The error of the host, or the answer.
        error: io::Error,
    },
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
            Self::OtherGroup => f.write_str(
                "a group of devices of this type is not complete, and it has other arguments. \
                 Detach its devices first",
            ),
            Self::NotInGroup(number) => write!(
                f,
                "the device number {number:04X} does not belong to the group of devices of this \
                 type that is not complete"
            ),
            Self::File { name, reason } => write!(f, "the file {name:?} is not correct: {reason}"),
            Self::Unreachable { name, error } => {
                write!(f, "the disk {name:?} is not available: {error}")
            }
            Self::Host { name, error } => write!(f, "the host cannot open {name:?}: {error}"),
        }
    }
}

impl Error for ConfigurationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Host { error, .. } | Self::Unreachable { error, .. } => Some(error),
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

    /// Reads the answer to a question.
    ///
    /// - `value`: the answer.
    pub(crate) fn switch(self, value: &str) -> Result<bool, ConfigurationError> {
        match value.to_ascii_lowercase().as_str() {
            "yes" | "y" | "1" => Ok(true),
            "no" | "n" | "0" => Ok(false),
            _ => Err(self.error("the value must be yes or no")),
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

/// An option that starts with a dash, such as `-t 1500`, `-t1500` or `--mtu=1500`.
pub(crate) struct Switch {
    /// The letter, which identifies the option.
    pub(crate) letter: char,
    /// The names after two dashes.
    pub(crate) names: &'static [&'static str],
    /// The option has a value.
    pub(crate) has_value: bool,
}

/// The arguments of a device, divided into options and other arguments.
pub(crate) struct Options<'a> {
    /// The letter and the value of each option. The value is empty if the option has none.
    pub(crate) switches: Vec<(char, Argument<'a>)>,
    /// The other arguments.
    pub(crate) others: Vec<Argument<'a>>,
}

impl<'a> Options<'a> {
    /// Reads the arguments of a device. The options can be at all positions.
    ///
    /// - `arguments`: the arguments.
    /// - `switches`: the options that the device has.
    pub(crate) fn read(
        mut arguments: impl Iterator<Item = Argument<'a>>,
        switches: &[Switch],
    ) -> Result<Self, ConfigurationError> {
        let mut options = Self { switches: Vec::new(), others: Vec::new() };
        while let Some(argument) = arguments.next() {
            let (switch, value) = if let Some(name) = argument.text.strip_prefix("--") {
                let (name, value) = match name.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (name, None),
                };
                (switches.iter().find(|switch| switch.names.contains(&name)), value)
            } else if let Some(name) = argument.text.strip_prefix('-') {
                let mut letters = name.chars();
                let letter = letters.next();
                let value = Some(letters.as_str()).filter(|value| !value.is_empty());
                (switches.iter().find(|switch| Some(switch.letter) == letter), value)
            } else {
                options.others.push(argument);
                continue;
            };
            let switch = switch.ok_or_else(|| argument.unknown())?;
            let value = match (switch.has_value, value) {
                (true, Some(text)) => Argument { text, ..argument },
                (true, None) => {
                    arguments.next().ok_or_else(|| argument.error("its value is missing"))?
                }
                (false, None) => Argument { text: "", ..argument },
                (false, Some(_)) => return Err(argument.error("the option has no value")),
            };
            options.switches.push((switch.letter, value));
        }
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_have_many_forms() {
        let switches = [
            Switch { letter: 't', names: &["mtu"], has_value: true },
            Switch { letter: 'd', names: &["debug"], has_value: false },
        ];
        let read = |line: &str| {
            let arguments: Vec<_> = line.split(' ').map(str::to_owned).collect();
            let options = Options::read(Argument::all(&arguments, 0), &switches);
            options.map(|options| {
                let switches = options.switches.iter();
                let others = options.others.iter().map(|other| other.text.to_owned());
                let switches: Vec<_> =
                    switches.map(|(letter, value)| format!("{letter}{}", value.text)).collect();
                (switches, others.collect::<Vec<_>>())
            })
        };
        let expected = (vec!["t15".to_owned(), "d".into()], vec!["one".to_owned(), "two".into()]);
        for line in ["-t 15 -d one two", "one --mtu=15 two --debug", "-t15 one -d two"] {
            assert_eq!(read(line).unwrap(), expected, "{line}");
        }
        for line in ["-x", "--mt=1", "-t", "-d5", "--debug=1"] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
