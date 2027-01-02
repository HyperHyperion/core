// SPDX-License-Identifier: QPL-1.0

//! The emulator program with a command line.
//!
//! - `arguments` describes the arguments of the program.
//! - `session` runs a machine and shows its messages.
//! - `converter` converts the records of data sets.
//! - `dataset` lists and reads the data sets on a disk.
//! - `disk` does the functions for disk images.
//! - `tape` does the functions for tape files.
//! - `editor` changes the line that the operator types.
//! - `screen` writes on the terminal of the host.

mod arguments;
mod cms;
mod converter;
mod dataset;
mod disk;
mod editor;
mod screen;
mod session;
mod tape;
mod time;

use std::error::Error;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;
use hh_system::Symbols;
use hh_system::config::{Format, MachineConfig};

use arguments::{Arguments, Command, ConfigCommand};

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let result = match &arguments.command {
        None => session::run(&arguments),
        Some(Command::Config(ConfigCommand::Check { file })) => check(file),
        Some(Command::Config(ConfigCommand::Convert { old, new })) => convert(old, new),
        Some(Command::Config(ConfigCommand::Schema)) => {
            std::io::stdout().write_all(MachineConfig::schema().as_bytes()).map_err(Into::into)
        }
        Some(Command::Disk(command)) => disk::run(command),
        Some(Command::Tape { code_page, command }) => tape::run(code_page, command),
        Some(Command::Dataset { code_page, command }) => dataset::run(code_page, command),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The program that reads the output, such as `head`, does not want more.
        Err(error) if is_end_of_output(&*error) => ExitCode::SUCCESS,
        Err(error) => {
            // The terminal can be absent. `eprintln!` then causes a panic.
            let _ = writeln!(std::io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    }
}

/// Returns true if an error shows that no program reads the output.
///
/// - `error`: the error.
fn is_end_of_output(error: &(dyn Error + 'static)) -> bool {
    error.downcast_ref::<io::Error>().is_some_and(|error| error.kind() == ErrorKind::BrokenPipe)
}

/// Examines a configuration file.
///
/// - `file`: the name of the file.
fn check(file: &Path) -> Result<(), Box<dyn Error>> {
    let (_, notes) = MachineConfig::load(file, &Symbols::new())?;
    notes.iter().for_each(|note| eprintln!("{note}"));
    println!("{} is correct", file.display());
    Ok(())
}

/// Writes a configuration in a different format. The new file must not exist.
///
/// - `old`: the name of the file.
/// - `new`: the name of the new file. It also selects the format.
fn convert(old: &Path, new: &Path) -> Result<(), Box<dyn Error>> {
    let (text, notes) = MachineConfig::convert(old, Format::of(new), &Symbols::new())?;
    notes.iter().for_each(|note| eprintln!("{note}"));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(new)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|error| format!("{}: {error}", new.display()))?;
    println!("{} is ready", new.display());
    Ok(())
}
