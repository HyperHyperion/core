// SPDX-License-Identifier: QPL-1.0

//! The arguments of the program.

use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};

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
    /// Makes, examines and copies disk images
    #[command(subcommand)]
    Disk(DiskCommand),
    /// Makes, lists, reads and copies tape files
    Tape {
        /// The code page that converts the names and the text, such as 819/1047
        #[arg(long, global = true, value_name = "NAME", default_value = "default")]
        code_page: String,
        #[command(subcommand)]
        command: TapeCommand,
    },
    /// Lists, reads and loads the data sets on a disk of MVS
    Dataset {
        /// The code page that converts the names and the text, such as 819/1047
        #[arg(long, global = true, value_name = "NAME", default_value = "default")]
        code_page: String,
        #[command(subcommand)]
        command: DatasetCommand,
    },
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

/// A function for disk images.
#[derive(Subcommand)]
pub enum DiskCommand {
    /// Makes an empty disk
    Create {
        /// The new file. A file that exists does not change
        file: PathBuf,
        /// The type of the disk, such as 3390-3 or 3370
        #[arg(value_name = "TYPE")]
        disk_type: String,
        /// The name of the volume, with six characters or less. Without it, the disk has no label
        volume: Option<String>,
        /// The number of cylinders, or the number of blocks of a disk with blocks. Without this
        /// option, the type gives the size
        #[arg(short, long, value_name = "NUMBER")]
        size: Option<u32>,
        /// Adds the alternate cylinders of the type
        #[arg(short, long, conflicts_with = "size")]
        alternate: bool,
        #[command(flatten)]
        format: ImageFormat,
    },
    /// Describes a disk image
    Info {
        #[command(flatten)]
        source: ImageSource,
    },
    /// Reads a complete disk image and shows each error
    Check {
        #[command(flatten)]
        source: ImageSource,
    },
    /// Makes a copy with a different format. Without an option for the format, the copy is not
    /// compressed
    Copy {
        #[command(flatten)]
        source: ImageSource,
        /// The new file. A file that exists does not change
        new: PathBuf,
        #[command(flatten)]
        format: ImageFormat,
    },
}

/// A function for tape files. The extension of a new file selects its format: aws, het or fkt.
#[derive(Subcommand)]
pub enum TapeCommand {
    /// Makes an empty tape. Without a name, the tape has no labels
    Create {
        /// The new file. A file that exists does not change
        file: PathBuf,
        /// The name of the tape
        name: Option<String>,
        /// The name of its owner
        #[arg(default_value = "")]
        owner: String,
        #[command(flatten)]
        format: TapeFormatOptions,
    },
    /// Lists the data sets of a tape with labels
    List {
        /// The file of the tape
        file: PathBuf,
    },
    /// Shows each file between two tape marks, with its blocks and its labels
    Map {
        /// The file of the tape
        file: PathBuf,
    },
    /// Reads a data set, and writes it to the output
    Read {
        /// The file of the tape
        file: PathBuf,
        /// The number of the data set on the tape, from 1
        #[arg(default_value_t = 1)]
        number: u32,
        /// Does not examine the labels. The number is then that of the file between two tape marks
        #[arg(short, long)]
        no_labels: bool,
        /// Writes the blocks as they are on the tape
        #[arg(short, long, conflicts_with_all = ["Conversion", "format", "record_length"])]
        blocks: bool,
        /// The format of the records, such as FB. Without it, the label gives the format
        #[arg(short, long, value_name = "RECFM")]
        format: Option<hh_volume::RecordFormat>,
        /// The number of bytes in a record. Without it, the label gives the length
        #[arg(short, long, value_name = "BYTES")]
        record_length: Option<u32>,
        #[command(flatten)]
        conversion: Conversion,
        /// Writes to this new file, and not to the output. A file that exists does not change
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Copies a tape to a new file, which can have a different format
    Copy {
        /// The file of the tape
        file: PathBuf,
        /// The new file. A file that exists does not change
        new: PathBuf,
        #[command(flatten)]
        format: TapeFormatOptions,
    },
    /// Copies the files of a tape to more than one new tape
    Split {
        /// The file of the tape
        file: PathBuf,
        /// A new file, and how many files between tape marks it gets. The last new file needs no
        /// number, and then gets all remaining files
        #[arg(required = true, value_name = "NEW [COUNT]")]
        parts: Vec<String>,
        #[command(flatten)]
        format: TapeFormatOptions,
    },
    /// Makes a tape with data sets from files. Each line becomes a record of fixed length
    Build {
        /// The new file. A file that exists does not change
        file: PathBuf,
        /// The files with the data. A name that starts with @ is for a list of files. In the list,
        /// the word BIN before a name is for a binary file
        #[arg(required = true, value_name = "SOURCE")]
        sources: Vec<String>,
        /// The name of the tape. Without it, the tape has no labels
        #[arg(short, long, value_name = "NAME", requires = "dataset")]
        volume: Option<String>,
        /// The name of the data set, with 17 characters or less
        #[arg(short, long, value_name = "NAME", requires = "volume")]
        dataset: Option<String>,
        /// The number of bytes in a record
        #[arg(short, long, value_name = "BYTES", default_value_t = 80)]
        record_length: u32,
        /// The number of records in a block
        #[arg(short, long, value_name = "NUMBER", default_value_t = 1,
              value_parser = clap::value_parser!(u32).range(1..))]
        blocking: u32,
        /// The files are not text, and their data do not change
        #[arg(long)]
        binary: bool,
        /// Each file becomes a data set
        #[arg(short, long)]
        separate: bool,
        /// Writes the labels in ASCII
        #[arg(long, requires = "volume")]
        ascii_labels: bool,
        #[command(flatten)]
        format: TapeFormatOptions,
    },
    /// Lists, loads and dumps the files of CMS on a tape
    #[command(subcommand)]
    Cms(CmsCommand),
}

/// A function for the files of CMS on a tape.
#[derive(Subcommand)]
pub enum CmsCommand {
    /// Lists the files
    List {
        /// The file of the tape
        file: PathBuf,
    },
    /// Writes files of the tape to new files of the host
    Load {
        /// The control file, which selects the files and gives their contents
        control: PathBuf,
        /// The file of the tape
        file: PathBuf,
    },
    /// Makes a tape from files of the host
    Dump {
        /// The control file, which describes the files
        control: PathBuf,
        /// The new file of the tape. A file that exists does not change
        file: PathBuf,
        /// Uses the format of the command TAPE, which early versions of CMS can read. Without this
        /// option, the tape is for the program VMFPLC2
        #[arg(short, long)]
        tape_command: bool,
        #[command(flatten)]
        format: TapeFormatOptions,
    },
}

/// The format of a new tape file.
#[derive(Args)]
pub struct TapeFormatOptions {
    /// The compression method. Usually, only a file with the extension het is compressed
    #[arg(short, long, value_name = "METHOD")]
    pub compress: Option<Method>,
    /// The level of the compression. Level 9 makes the smallest file
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=9))]
    pub level: Option<u32>,
    /// The largest number of bytes in a part of a block, from 4096 to 65535
    #[arg(long, value_name = "BYTES", value_parser = clap::value_parser!(u32).range(4096..=65535))]
    pub chunk_size: Option<u32>,
}

/// A function for the data sets on a disk.
#[derive(Subcommand)]
pub enum DatasetCommand {
    /// Lists the data sets
    List {
        #[command(flatten)]
        source: ImageSource,
        /// Selects the data sets. The character * is for any characters, such as SYS1.*
        #[arg(default_value = "*")]
        pattern: String,
    },
    /// Lists the members of a partitioned data set
    Members {
        #[command(flatten)]
        source: ImageSource,
        /// The name of the data set
        name: String,
    },
    /// Reads a data set or a member, and writes it to the output
    Read {
        #[command(flatten)]
        source: ImageSource,
        /// The name of the data set, and of the member, such as SYS1.MACLIB(ACB)
        name: String,
        #[command(flatten)]
        conversion: Conversion,
        /// Writes to this new file, and not to the output. A file that exists does not change
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Writes each member of a partitioned data set to a file
    Extract {
        #[command(flatten)]
        source: ImageSource,
        /// The name of the data set
        name: String,
        /// The directory for the files. Files that exist do not change
        directory: PathBuf,
        #[command(flatten)]
        conversion: Conversion,
        /// The end of each file name, such as .asm
        #[arg(long, value_name = "TEXT", default_value = "")]
        suffix: String,
    },
    /// Corrects the addresses in the lists of programs in SYS1.SVCLIB of OS/360. This is necessary
    /// after the members of the library got new positions
    CorrectSvclib {
        #[command(flatten)]
        source: ImageSource,
    },
    /// Makes a new disk with data sets from files
    Load {
        /// The description of the disk, which has the same format as for the Hyperion program
        /// dasdload
        layout: PathBuf,
        /// The new file. A file that exists does not change
        file: PathBuf,
        /// Adds the alternate cylinders of the type, if the description does not give the size
        #[arg(short, long)]
        alternate: bool,
        #[command(flatten)]
        format: ImageFormat,
    },
}

/// The conversion of the data of a data set. Without an option, the data stay as they are.
#[derive(Clone, Copy, Args)]
pub struct Conversion {
    /// Makes lines of text. Without this option, the data stay as they are
    #[arg(short, long)]
    pub text: bool,
    /// Makes lines of text without the sequence numbers in columns 73 to 80
    #[arg(short, long)]
    pub cards: bool,
}

/// The disk image that a function reads.
#[derive(Args)]
pub struct ImageSource {
    /// The disk image. If the disk has more than one file, this is the first one
    pub file: PathBuf,
    /// The name of the shadow files, such as disk_1.sha. The function then also uses the changes
    /// in these files
    #[arg(long, value_name = "FILE")]
    pub shadow: Option<PathBuf>,
}

/// The format of a new disk image.
#[derive(Args)]
pub struct ImageFormat {
    /// Makes a compressed image
    #[arg(short, long, value_name = "METHOD")]
    pub compress: Option<Method>,
    /// Makes an image that can be larger than 2 GB, or larger than 4 GB if it is compressed
    #[arg(short, long)]
    pub large: bool,
}

/// A compression method.
#[derive(Clone, Copy, ValueEnum)]
pub enum Method {
    /// The compressed format, but the data stay as they are
    None,
    /// The usual method, which is fast
    Zlib,
    /// A method that makes smaller files, but is much slower
    Bzip2,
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
