// SPDX-License-Identifier: QPL-1.0

//! The commands that the operator types.
//!
//! Each command is a [`CommandEntry`] in a table of one of the modules below. To add a command,
//! add an entry. The names agree with those of Hyperion. A name that is not in a table can be a
//! property of the configuration, such as `mainsize`.

mod control;
mod devices;
mod display;
mod general;

use std::error::Error;
use std::sync::Arc;
use std::{fmt, thread};

use hh_machine::{LoadError, Machine, MachineError};
use hh_service::SendError;

use crate::automatic::RuleError;
use crate::config::Format;
use crate::emulator::{HasEnded, OrderError};
use crate::{CommandInfo, DeviceError, Emulator, Event, words};

/// The reason why a command was not successful.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError(String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for CommandError {}

/// Lets `?` change each of these errors into a [`CommandError`].
macro_rules! command_errors {
    ($($error:ty),* $(,)?) => {$(
        impl From<$error> for CommandError {
            fn from(error: $error) -> Self {
                Self(error.to_string())
            }
        }
    )*};
}

command_errors!(
    String,
    &str,
    DeviceError,
    HasEnded,
    LoadError,
    MachineError,
    OrderError,
    RuleError,
    SendError,
);

/// The response to a command: some lines of text.
pub type Reply = Result<Vec<String>, CommandError>;

/// Commands of a different part of the program, such as a network interface.
pub trait Extension: Send + Sync {
    /// Returns the descriptions of the commands.
    fn commands(&self) -> &'static [CommandInfo];

    /// Does a command.
    ///
    /// - `emulator`: the system.
    /// - `name`: the name, in lowercase letters.
    /// - `arguments`: the arguments.
    fn run(
        &self,
        emulator: &Emulator,
        name: &str,
        arguments: &[&str],
    ) -> Result<Vec<String>, String>;
}

/// The function of a command.
#[derive(Clone, Copy)]
enum Function {
    /// The command does not need the full machine. It is possible while the CPUs run.
    Direct(fn(&Context, &[&str]) -> Reply),
    /// The same, but the argument is the text after the name of the command, with all its
    /// spaces and quotation marks.
    Text(fn(&Context, &str) -> Reply),
    /// The command needs the full machine. The CPUs wait during the command.
    Machine(fn(&Context, &mut Machine, &[&str]) -> Reply),
}

/// A command.
struct CommandEntry {
    /// The names. The first one is the usual name.
    names: &'static [&'static str],
    /// The arguments, for the operator.
    usage: &'static str,
    /// One sentence that tells what the command does.
    summary: &'static str,
    function: Function,
}

impl CommandEntry {
    /// Returns the description of the command.
    fn info(&self) -> CommandInfo {
        CommandInfo { names: self.names, usage: self.usage, summary: self.summary }
    }
}

/// All commands.
const COMMANDS: [&[CommandEntry]; 4] =
    [control::COMMANDS, devices::COMMANDS, display::COMMANDS, general::COMMANDS];

/// The statements of Hyperion that have no effect in this program. The system accepts them, so
/// that the configuration files of Hyperion stay usable.
const WITHOUT_EFFECT: &[&str] = &[
    "asn_and_lx_reuse",
    "alrf",
    "autoinit",
    "automount",
    "auto_scsi_mount",
    "cckd",
    "conkpalv",
    "cmdsep",
    "cnslprio",
    "cpuidfmt",
    "cpuprio",
    "default_store",
    "devprio",
    "devtmax",
    "ecpsvm",
    "engines",
    "evm",
    "hercnice",
    "hercprio",
    "http",
    "httpport",
    "httproot",
    "impl_reset",
    "ldmod",
    "legacy",
    "logopt",
    "modpath",
    "mounted_tape_reinit",
    "msglevel",
    "msglvl",
    "netdev",
    "numvec",
    "ostailor",
    "panopt",
    "panrate",
    "pantitle",
    "pgmprdos",
    "rmmod",
    "sclproot",
    "shcmdopt",
    "shrdport",
    "srvprio",
    "stsi",
    "timerint",
    "todprio",
    "toddrag",
    "traceopt",
    "vmd250opt",
];

/// The source of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The operator, or the configuration.
    Operator,
    /// A program in the machine. Its CPU waits for the response.
    Guest,
}

/// The state of the system for one command.
#[derive(Clone)]
pub(crate) struct Context {
    emulator: Emulator,
    origin: Origin,
    /// The address of the CPU for the command.
    cpu: u16,
    /// The number of scripts that contain this command.
    depth: usize,
}

impl Context {
    /// Makes the state for a command that is not in a script.
    ///
    /// - `emulator`: the system.
    /// - `origin`: the source of the command.
    pub(crate) fn new(emulator: Emulator, origin: Origin) -> Self {
        let cpu = emulator.target();
        Self { emulator, origin, cpu, depth: 0 }
    }

    /// Does a command, and returns its response.
    ///
    /// - `line`: the command.
    pub(crate) fn run(&self, line: &str) -> Reply {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', '*']) {
            return Ok(Vec::new());
        }
        if !line.starts_with(|first: char| first.is_ascii_alphabetic()) {
            return self.enter(line);
        }
        let words = words(line);
        let Some((name, arguments)) = words.split_first() else { return Ok(Vec::new()) };
        let entry = find(name);
        match entry.map(|entry| entry.function) {
            Some(Function::Direct(function)) => {
                let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
                function(self, &arguments)
            }
            Some(Function::Text(function)) => function(self, line[name.len()..].trim()),
            Some(Function::Machine(function)) => {
                let arguments = arguments.to_vec();
                self.with_machine(move |context, machine| {
                    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
                    function(context, machine, &arguments)
                })
            }
            None => match self.extension(name) {
                Some((extension, _)) => {
                    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
                    let name = name.to_ascii_lowercase();
                    Ok(extension.run(&self.emulator, &name, &arguments)?)
                }
                None => self.run_property(name, arguments),
            },
        }
    }

    /// Finds a command of an extension.
    ///
    /// - `name`: the name. Lowercase and uppercase letters are the same.
    fn extension(&self, name: &str) -> Option<(Arc<dyn Extension>, CommandInfo)> {
        self.emulator.extensions().into_iter().find_map(|extension| {
            let has_name =
                |info: &&CommandInfo| info.names.iter().any(|one| one.eq_ignore_ascii_case(name));
            let info = *extension.commands().iter().find(has_name)?;
            Some((extension, info))
        })
    }

    /// Gives a line to a console in the window of the operator. If no console uses the prefix,
    /// `.` starts a command for the operating system, and `!` starts an urgent command.
    ///
    /// - `line`: the line with its prefix.
    fn enter(&self, line: &str) -> Reply {
        let is_urgent = line.starts_with('!');
        match (self.emulator.enter(line), line.strip_prefix(['.', '!'])) {
            (Err(DeviceError::NoConsole), Some(text)) => {
                self.emulator.send_command(text.trim(), is_urgent)?;
            }
            (result, _) => result?,
        }
        Ok(Vec::new())
    }

    /// Does a function with the full machine.
    ///
    /// - `function`: the function.
    fn with_machine(
        &self,
        function: impl FnOnce(&Self, &mut Machine) -> Reply + Send + 'static,
    ) -> Reply {
        let context = self.clone();
        let ask = move || {
            let emulator = context.emulator.clone();
            emulator.with_machine(move |machine| function(&context, machine))?
        };
        if self.origin == Origin::Operator {
            return ask();
        }
        // The machine becomes available only after this CPU got its response. Thus the operator
        // receives the response of the command.
        let emulator = self.emulator.clone();
        let thread = thread::Builder::new().name("command".to_owned());
        let result = thread.spawn(move || match ask() {
            Ok(lines) => lines.into_iter().for_each(|line| emulator.tell(Event::Message(line))),
            Err(error) => emulator.tell(Event::Error(error.to_string())),
        });
        match result {
            Ok(_) => Ok(Vec::new()),
            Err(error) => Err(format!("the host cannot start a thread: {error}").into()),
        }
    }

    /// Shows or changes a property of the configuration.
    ///
    /// - `name`: the name.
    /// - `arguments`: the new value, or nothing to show the value.
    fn run_property(&self, name: &str, arguments: &[String]) -> Reply {
        let unknown = || CommandError(format!("the command {name:?} does not exist"));
        if WITHOUT_EFFECT.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            return Ok(vec![format!("{} has no effect", name.to_ascii_uppercase())]);
        }
        let mut example = self.emulator.properties();
        let is_property = |arguments: &[&str]| example.set(name, arguments).is_some();
        if arguments.is_empty() {
            // An incorrect value also shows that the property exists.
            let mut is_property = is_property;
            return if is_property(&["?"]) {
                Ok(vec![self.show_property(name)])
            } else {
                Err(unknown())
            };
        }
        let (name, arguments) = (name.to_owned(), arguments.to_vec());
        let error = unknown();
        self.with_machine(move |context, machine| {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            context.emulator.change_property(machine, &name, &arguments).ok_or(error)??;
            Ok(Vec::new())
        })
    }

    /// Returns the value of a property.
    ///
    /// - `name`: the name.
    fn show_property(&self, name: &str) -> String {
        let (text, _) = self.emulator.properties().to_text(Format::Hyperion);
        let is_property = |line: &&str| {
            line.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case(name))
        };
        match text.lines().find(is_property) {
            Some(line) => line.split_whitespace().collect::<Vec<_>>().join(" "),
            None => format!("{} has its usual value", name.to_ascii_uppercase()),
        }
    }
}

/// Returns a description of all commands.
pub(crate) fn describe() -> Vec<CommandInfo> {
    COMMANDS.into_iter().flatten().map(CommandEntry::info).collect()
}

/// Returns the command with a name.
///
/// - `name`: the name. Lowercase and uppercase letters are the same.
fn find(name: &str) -> Option<&'static CommandEntry> {
    let has_name =
        |entry: &&CommandEntry| entry.names.iter().any(|known| known.eq_ignore_ascii_case(name));
    COMMANDS.into_iter().flatten().find(has_name)
}

/// Returns the error for a command with incorrect arguments.
///
/// - `name`: the name of the command.
fn usage(name: &str) -> CommandError {
    let usage = find(name).map_or("", |entry| entry.usage);
    CommandError(format!("use the command like this: {name} {usage}"))
}

/// Examines if a word is an abbreviation of a different one.
///
/// - `word`: the word.
/// - `full`: the full word, in lowercase letters.
/// - `shortest`: the smallest number of letters.
fn is_abbreviation(word: &str, full: &str, shortest: usize) -> bool {
    word.len() >= shortest && full.starts_with(&word.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_contains_all_commands() {
        let document = include_str!("../../../docs/OPERATOR.md");
        for entry in COMMANDS.into_iter().flatten() {
            let usage = entry.usage.replace('|', "\\|");
            let first = format!("| `{}`", [entry.names[0], &usage].join(" ").trim_end());
            assert!(document.contains(&first), "{first}");
            assert!(document.contains(entry.summary), "{}: {}", entry.names[0], entry.summary);
            for name in entry.names {
                let times = COMMANDS.into_iter().flatten().filter(|one| one.names.contains(name));
                assert_eq!(times.count(), 1, "{name}");
            }
        }
    }
}
