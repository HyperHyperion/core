// SPDX-License-Identifier: QPL-1.0
// SCRIPT.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger,   1999-2012
//              (C) Copyright Ivan Warren, 2003-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// HSCCMD.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright TurboHercules SAS, 2011
//              (C) and others 2013-2023
// Translated to Rust from script.c and hsccmd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The configuration files of Hyperion.
//!
//! Each line has one statement. Hyperion does a statement when it reads it. Here, the statements
//! for the properties of the machine, the clock and the consoles go to the [`MachineConfig`]. All
//! other statements are operator commands, and they keep their sequence.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use hh_controllers::SHARED_DISK_PORT as DEFAULT_PORT;

use super::{
    Action, ConfigErrors, DeviceConfig, MachineConfig, Name, Note, Place, Step, failure, read_text,
};
use crate::{Symbols, words};

/// The largest number of files that are open at the same time because of `INCLUDE`.
const MOST_LEVELS: usize = 8;

/// The names of the first statement in old files, in the sequence of its words.
const OLD_STATEMENT: [&str; 7] =
    ["cpuserial", "cpumodel", "mainsize", "xpndsize", "cnslport", "numcpu", "loadparm"];

/// The result for one statement or for a part of it.
type Result<T = ()> = std::result::Result<T, String>;

/// Reads a file, and the files that it includes.
///
/// - `path`: the name of the file.
/// - `symbols`: the values of the symbols. The statement `DEFSYM` can define more.
pub(super) fn load(
    path: &Path,
    symbols: &Symbols,
) -> std::result::Result<(MachineConfig, Vec<Note>), ConfigErrors> {
    let mut reader = Reader {
        symbols,
        config: MachineConfig::default(),
        notes: Vec::new(),
        errors: Vec::new(),
        statements: 0,
        ignores_include_errors: false,
    };
    let place = Place { file: path.to_owned(), line: None };
    let text = read_text(path).map_err(|error| failure(place, error))?;
    reader.read(path, &text, 1);
    if reader.errors.is_empty() {
        Ok((reader.config, reader.notes))
    } else {
        Err(ConfigErrors(reader.errors))
    }
}

/// The state while the program reads files.
struct Reader<'a> {
    symbols: &'a Symbols,
    config: MachineConfig,
    notes: Vec<Note>,
    errors: Vec<Note>,
    /// The number of statements before the current one.
    statements: usize,
    /// A file that does not exist is not an error for `INCLUDE`.
    ignores_include_errors: bool,
}

impl Reader<'_> {
    /// Reads the statements of one file.
    ///
    /// - `path`: the name of the file.
    /// - `text`: the contents.
    /// - `level`: the number of open files.
    fn read(&mut self, path: &Path, text: &str, level: usize) {
        // Some editors for old systems put this character at the end of a file.
        let text = text.split('\x1A').next().unwrap_or_default();
        for (index, line) in text.lines().enumerate() {
            let place = Place { file: path.to_owned(), line: Some(index + 1) };
            let statement = self.symbols.resolve(line.trim());
            if statement.starts_with('*') {
                self.notes.push(Note { place, text: statement });
            } else if !statement.is_empty()
                && !statement.starts_with('#')
                && let Err(text) = self.statement(&statement, &place, level)
            {
                self.errors.push(Note { place, text });
            }
        }
    }

    /// Does one statement.
    ///
    /// - `statement`: the statement.
    /// - `place`: its position.
    /// - `level`: the number of open files.
    fn statement(&mut self, statement: &str, place: &Place, level: usize) -> Result {
        let words = words(statement);
        let Some((name, arguments)) = words.split_first() else { return Ok(()) };
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        self.statements += 1;
        match (name.to_ascii_lowercase().as_str(), &arguments[..]) {
            ("ignore", [what, ..]) if what.eq_ignore_ascii_case("include_errors") => {
                self.ignores_include_errors = true;
            }
            ("include", [file, ..]) => return self.include(Path::new(file), place, level),
            ("defsym", [name]) => self.symbols.define(*name, ""),
            ("defsym", [name, value]) => self.symbols.define(*name, *value),
            _ if is_device(name) => {
                let [device_type, arguments @ ..] = &arguments[..] else {
                    return Err("the device type is not given".to_owned());
                };
                let device = DeviceConfig {
                    numbers: name.parse()?,
                    device_type: (*device_type).to_owned(),
                    arguments: arguments.iter().map(|&argument| argument.to_owned()).collect(),
                };
                self.step(place, Action::Attach(device));
            }
            _ if self.statements == 1 && name.len() == 6 && arguments.len() == 6 => {
                for (name, value) in OLD_STATEMENT.iter().zip([name].into_iter().chain(&words[1..]))
                {
                    self.config.set(name, &[value]).unwrap_or(Ok(()))?;
                }
            }
            (name, _) => match self.config.set(name, &arguments) {
                Some(result) => return result.map_err(|error| format!("{name}: {error}")),
                None => {
                    // The comment after the command goes away.
                    let words: Vec<_> = words.iter().map(|word| quoted(word)).collect();
                    self.step(place, Action::Command(words.join(" ")));
                }
            },
        }
        Ok(())
    }

    /// Adds a step.
    ///
    /// - `place`: the position of the statement.
    /// - `action`: the action.
    fn step(&mut self, place: &Place, action: Action) {
        self.config.steps.push(Step { place: place.clone(), action });
    }

    /// Reads a different file, and then continues with this one.
    ///
    /// - `file`: the name of the file.
    /// - `place`: the position of the statement.
    /// - `level`: the number of open files.
    fn include(&mut self, file: &Path, place: &Place, level: usize) -> Result {
        if level == MOST_LEVELS {
            return Err(format!("more than {MOST_LEVELS} files include each other"));
        }
        match read_text(file) {
            Ok(text) => self.read(file, &text, level + 1),
            Err(error) => {
                let text = format!("{}: {error}", file.display());
                if !self.ignores_include_errors {
                    return Err(text);
                }
                self.notes.push(Note { place: place.clone(), text });
            }
        }
        Ok(())
    }
}

/// Returns true if the first word of a statement is a device number.
///
/// - `word`: the word.
fn is_device(word: &str) -> bool {
    word.contains([':', '-', '.', ','])
        || word.len() <= 4 && word.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl MachineConfig {
    /// Changes a property with a statement of Hyperion. The result is `None` if the statement
    /// does not change a property. The statement is then a command, or it asks for the value.
    ///
    /// - `name`: the name of the statement.
    /// - `arguments`: its other words.
    pub fn set(&mut self, name: &str, arguments: &[&str]) -> Option<Result> {
        let Self { machine, clock, console, sharing, .. } = self;
        if arguments.is_empty() {
            return None;
        }
        Some(match name.to_ascii_lowercase().as_str() {
            "archlvl" | "archmode" => value(&mut machine.architecture, arguments),
            "numcpu" => value(&mut machine.cpus, arguments),
            "maxcpu" => value(&mut machine.max_cpus, arguments),
            "mainsize" => value(&mut machine.main_storage, without_lock(arguments)),
            "xpndsize" => value(&mut machine.expanded_storage, without_lock(arguments)),
            "cpuserial" => value(&mut machine.serial, arguments),
            "cpumodel" => value(&mut machine.model, arguments),
            "cpuverid" => {
                let (arguments, is_forced) = match arguments {
                    [version, force] if force.eq_ignore_ascii_case("force") => ([*version], true),
                    [version] => ([*version], false),
                    _ => return Some(Err(WRONG_COUNT.to_owned())),
                };
                machine.always_has_version = is_forced.then_some(true);
                value(&mut machine.version, &arguments)
            }
            "manufacturer" => value(&mut machine.manufacturer, arguments),
            // The other words are the names of the capacity models, which the machine does not
            // have. `*` and `=` select the usual name.
            "model" => match arguments[0] {
                "*" => Ok(()),
                "=" => {
                    machine.model_name = None;
                    Ok(())
                }
                name => value::<Name<16>>(&mut machine.model_name, &[name]),
            },
            "plant" => value(&mut machine.plant, arguments),
            "lparnum" => value(&mut machine.partition, arguments),
            "lparname" => value(&mut machine.partition_name, arguments),
            "loadparm" => value(&mut machine.load_parameter, arguments),
            "codepage" if arguments[0].eq_ignore_ascii_case("maint") => return None,
            "codepage" => value(&mut machine.code_page, arguments),
            "legacysenseid" => switch(&mut machine.legacy_sense_id, arguments),
            "sysepoch" => {
                let (epoch, offset) = arguments.split_at(1);
                value(&mut clock.epoch, epoch).and_then(|()| match offset {
                    [] => {
                        clock.year_offset = None;
                        Ok(())
                    }
                    offset => value(&mut clock.year_offset, offset),
                })
            }
            "yroffset" => value(&mut clock.year_offset, arguments),
            "tzoffset" => value(&mut clock.time_zone, arguments),
            "cnslport" => server(&mut console.address, &mut console.port, arguments),
            "shrdport" => match arguments {
                [word] if word.eq_ignore_ascii_case("start") => {
                    sharing.port = Some(DEFAULT_PORT);
                    Ok(())
                }
                [word] if word.eq_ignore_ascii_case("stop") => {
                    sharing.port = Some(0);
                    Ok(())
                }
                _ => server(&mut sharing.address, &mut sharing.port, arguments),
            },
            "herclogo" => value(&mut console.logo, arguments),
            _ => return None,
        })
    }
}

/// The message if a statement has too many or not enough words.
const WRONG_COUNT: &str = "the number of arguments is not correct";

/// Changes a property. The statement has one argument.
///
/// - `property`: the property.
/// - `arguments`: the arguments.
fn value<T: FromStr<Err: fmt::Display>>(property: &mut Option<T>, arguments: &[&str]) -> Result {
    let [text] = arguments else { return Err(WRONG_COUNT.to_owned()) };
    *property = Some(text.parse().map_err(|error| format!("{text}: {error}"))?);
    Ok(())
}

/// Changes the address and the port of a server. The argument is `port` or `address:port`.
///
/// - `address`, `port`: the properties.
/// - `arguments`: the arguments.
fn server(address: &mut Option<String>, port: &mut Option<u16>, arguments: &[&str]) -> Result {
    let [text] = arguments else { return Err(WRONG_COUNT.to_owned()) };
    let (host, number) = text.rsplit_once(':').unwrap_or(("", text));
    value(port, &[number])?;
    *address = Some(host).filter(|host| !host.is_empty()).map(str::to_owned);
    Ok(())
}

/// Changes a property that can be on or off.
///
/// - `property`: the property.
/// - `arguments`: the arguments.
fn switch(property: &mut Option<bool>, arguments: &[&str]) -> Result {
    let [text] = arguments else { return Err(WRONG_COUNT.to_owned()) };
    *property = Some(match text.to_ascii_lowercase().as_str() {
        "on" | "enable" | "enabled" => true,
        "off" | "disable" | "disabled" => false,
        _ => return Err(format!("{text} is not ENABLE or DISABLE")),
    });
    Ok(())
}

/// Removes the word `UNLOCKED` after the size of a storage. The host can always move a storage
/// to a disk, and thus the word has no effect.
///
/// - `arguments`: the arguments.
fn without_lock<'a, 'b>(arguments: &'a [&'b str]) -> &'a [&'b str] {
    match arguments {
        [size, word] if is_abbreviation(word, "unlocked", 3) => std::slice::from_ref(size),
        _ => arguments,
    }
}

/// Returns true if a word is an abbreviation of a different word.
///
/// - `word`: the word.
/// - `full`: the full word, in lowercase letters.
/// - `shortest`: the smallest number of letters.
fn is_abbreviation(word: &str, full: &str, shortest: usize) -> bool {
    word.len() >= shortest && full.starts_with(&word.to_ascii_lowercase())
}

/// Writes a configuration. Hyperion can read the result. All configurations are possible.
///
/// - `config`: the configuration.
pub(super) fn write(config: &MachineConfig) -> (String, Vec<String>) {
    let MachineConfig { machine, clock, console, sharing, steps } = config;
    let mut lines = Vec::new();
    let mut add = |name: &str, value: Option<String>| {
        lines.extend(value.map(|value| format!("{name:<13} {value}")));
    };
    let switch = |is_on: bool| if is_on { "ENABLE" } else { "DISABLE" }.to_owned();
    add("ARCHLVL", text(&machine.architecture));
    add("CPUSERIAL", text(&machine.serial));
    add("CPUMODEL", text(&machine.model));
    let force = if machine.always_has_version == Some(true) { " FORCE" } else { "" };
    add("CPUVERID", text(&machine.version).map(|version| version + force));
    add("MAXCPU", text(&machine.max_cpus));
    add("NUMCPU", text(&machine.cpus));
    add("MAINSIZE", text(&machine.main_storage));
    add("XPNDSIZE", text(&machine.expanded_storage));
    add("MANUFACTURER", text(&machine.manufacturer));
    add("MODEL", text(&machine.model_name));
    add("PLANT", text(&machine.plant));
    add("LPARNUM", text(&machine.partition));
    add("LPARNAME", machine.partition_name.as_deref().map(quoted));
    add("LOADPARM", machine.load_parameter.as_deref().map(quoted));
    add("CODEPAGE", machine.code_page.clone());
    add("LEGACYSENSEID", machine.legacy_sense_id.map(switch));
    add("SYSEPOCH", text(&clock.epoch));
    // `SYSEPOCH` sets the year offset to zero. Thus this statement is after it.
    add("YROFFSET", text(&clock.year_offset));
    add("TZOFFSET", text(&clock.time_zone));
    let server = |address: &Option<String>, port: Option<u16>| {
        let address = address.as_ref().map(|address| format!("{address}:")).unwrap_or_default();
        port.map(|port| format!("{address}{port}"))
    };
    add("CNSLPORT", server(&console.address, console.port));
    add("SHRDPORT", server(&sharing.address, sharing.port));
    add("HERCLOGO", console.logo.as_ref().map(|logo| quoted(&logo.to_string_lossy())));
    for step in steps {
        lines.push(match &step.action {
            Action::Command(command) => command.clone(),
            Action::Attach(device) => {
                let arguments = device.arguments.iter().map(|argument| quoted(argument));
                let first = format!("{:<7} {}", device.numbers.to_string(), device.device_type);
                [first].into_iter().chain(arguments).collect::<Vec<_>>().join(" ")
            }
        });
    }
    (lines.join("\n") + "\n", Vec::new())
}

/// Returns the text of a property, if it has a value.
///
/// - `property`: the property.
fn text<T: fmt::Display>(property: &Option<T>) -> Option<String> {
    property.as_ref().map(T::to_string)
}

/// Puts a word in quotation marks or apostrophes, if this is necessary.
///
/// - `word`: the word.
fn quoted(word: &str) -> String {
    let is_simple = !word.is_empty()
        && !word.starts_with('#')
        && !word.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'');
    match word.contains('"') {
        _ if is_simple => word.to_owned(),
        true => format!("'{word}'"),
        false => format!("\"{word}\""),
    }
}
