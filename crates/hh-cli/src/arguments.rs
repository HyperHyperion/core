// SPDX-License-Identifier: QPL-1.0

//! The arguments of the program.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

/// The configuration files that the program looks for, if the user gives no name.
const USUAL_CONFIGS: [&str; 4] =
    ["hyperhyperion.toml", "hyperhyperion.yaml", "hyperhyperion.json", "hercules.cnf"];
/// The script that the program looks for, if the user gives no name.
const USUAL_SCRIPT: &str = "hercules.rc";

/// An emulator for System/370, ESA/390 and z/Architecture mainframes.
#[derive(Parser)]
#[command(name = "hyperhyperion", version, args_conflicts_with_subcommands = true)]
pub struct Arguments {
    /// The configuration file. Without this option, the program uses hyperhyperion.toml,
    /// hyperhyperion.yaml, hyperhyperion.json or hercules.cnf in the current directory
    #[arg(short = 'f', long, value_name = "FILE", env = "HERCULES_CNF")]
    config: Option<PathBuf>,

    /// A file with operator commands that the program does after the start. Without this option,
    /// the program uses hercules.rc in the current directory, if it exists
    #[arg(short = 'r', long, value_name = "FILE", env = "HERCULES_RC")]
    script: Option<PathBuf>,

    /// Defines a symbol for the configuration file and for the commands
    #[arg(short, long = "symbol", value_name = "NAME=VALUE", value_parser = symbol)]
    pub symbols: Vec<(String, String)>,

    /// Reads and writes lines of text without control of the terminal. This is automatic if the
    /// input or the output is not a terminal
    #[arg(short, long)]
    pub plain: bool,

    /// Opens an address for a program that controls the emulator: the path of a Unix socket, a
    /// TCP port, or HOST:PORT. A port needs a token in the environment variable
    /// HYPERHYPERION_CONTROL_TOKEN. "stdio" uses the standard input and output, and no window
    #[arg(short, long, value_name = "ADDRESS")]
    pub control: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A function that does not run a machine.
#[derive(Subcommand)]
pub enum Command {
    /// Does work with configuration files
    #[command(subcommand)]
    Config(ConfigCommand),
}

/// A function for configuration files.
#[derive(Subcommand)]
pub enum ConfigCommand {
    /// Examines a configuration file
    Check {
        /// The configuration file
        file: PathBuf,
    },
    /// Writes a configuration in a different format. The names of the files select the formats:
    /// .toml, .yaml, .json, or a different name for the format of Hyperion
    Convert {
        /// The configuration file
        old: PathBuf,
        /// The new file
        new: PathBuf,
    },
    /// Shows the JSON Schema of the formats TOML, YAML and JSON. An editor can use it
    Schema,
}

impl Arguments {
    /// Returns the name of the configuration file.
    pub fn config(&self) -> Result<PathBuf, String> {
        let usual = || USUAL_CONFIGS.into_iter().map(PathBuf::from).find(|path| path.exists());
        self.config.clone().or_else(usual).ok_or_else(|| {
            "There is no configuration file. Give its name with the option -f.".to_owned()
        })
    }

    /// Returns the name of the script with the first commands.
    pub fn script(&self) -> Option<PathBuf> {
        let usual = || Path::new(USUAL_SCRIPT).exists().then(|| USUAL_SCRIPT.into());
        self.script.clone().or_else(usual)
    }
}

/// Reads the definition of a symbol.
///
/// - `text`: the name, an equal sign and the value.
fn symbol(text: &str) -> Result<(String, String), &'static str> {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), value.to_owned())),
        _ => Err("the definition must be NAME=VALUE"),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_arguments_are_correct() {
        Arguments::command().debug_assert();
        let arguments = Arguments::parse_from(["x", "-f", "a.cnf", "-r", "b.rc", "-s", "A=1=2"]);
        assert_eq!(arguments.config(), Ok("a.cnf".into()));
        assert_eq!(arguments.script(), Some("b.rc".into()));
        assert_eq!(arguments.symbols, [("A".to_owned(), "1=2".to_owned())]);
        assert!(Arguments::try_parse_from(["x", "-s", "=1"]).is_err());
    }
}
