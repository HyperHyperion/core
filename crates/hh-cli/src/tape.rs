// SPDX-License-Identifier: QPL-1.0

//! The functions for tape files.

use std::io::{self, Write};
use std::path::Path;

use hh_text::CodePage;
use hh_volume::tape::{Tape, TapeDataset, TapeFormat, TapeOptions, create_tape};

use crate::arguments::{TapeCommand, TapeFormatOptions};
use crate::converter::{Converter, write_output};
use crate::disk::{Result, describe, report};

/// Does a function.
///
/// - `code_page`: the name of the code page.
/// - `command`: the function and its arguments.
pub fn run(code_page: &str, command: &TapeCommand) -> Result<()> {
    let page = CodePage::find(code_page)
        .ok_or_else(|| format!("the code page {code_page} does not exist"))?;
    let open = |file: &Path| Tape::open(file, page).map_err(|error| describe(file, error));
    match command {
        TapeCommand::Create { file, name, owner, format } => {
            let name = name.as_deref().map(|name| (name, owner.as_str()));
            create_tape(file, format.into(), page, name).map_err(|error| describe(file, error))?;
            report(std::slice::from_ref(file));
            Ok(())
        }
        TapeCommand::List { file } => list(&mut open(file)?).map_err(|error| describe(file, error)),
        TapeCommand::Map { file } => map(&mut open(file)?).map_err(|error| describe(file, error)),
        TapeCommand::Read {
            file,
            number,
            no_labels,
            blocks,
            format,
            record_length,
            conversion,
            output,
        } => {
            let mut tape = open(file)?;
            let mut used = TapeFormat::default();
            if *no_labels {
                tape.select(*number)?;
            } else {
                used = tape.dataset(*number)?.format.unwrap_or(used);
            }
            used.format = format.unwrap_or(used.format);
            used.record_length = record_length.unwrap_or(used.record_length);
            let converter = Converter::new(*conversion, page);
            write_output(output.as_deref(), |output| {
                if *blocks {
                    return tape.read(&mut |block| output.write_all(block));
                }
                let mut writer = converter.start(used.format, used.record_length as usize, output);
                tape.read(&mut |block| writer.write(block))
            })
        }
        TapeCommand::Copy { file, new, format } => {
            let mut tape = open(file)?;
            tape.rewind();
            tape.copy(new, format.into(), None).map_err(|error| describe(new, error))?;
            report(std::slice::from_ref(new));
            Ok(())
        }
        TapeCommand::Split { file, parts, format } => split(&mut open(file)?, parts, format),
    }
}

/// Lists the data sets of a tape with labels.
///
/// - `tape`: the tape.
fn list(tape: &mut Tape) -> io::Result<()> {
    let Some(name) = tape.name() else {
        return Err(io::Error::other("the tape has no labels. Use the command `tape map`"));
    };
    let mut output = io::stdout().lock();
    writeln!(output, "Tape {name} with the format {}\n", tape.format())?;
    writeln!(
        output,
        "{:>6} {:<17} {:<5} {:>6} {:>7}  {:<10} {:<10}",
        "Number", "Name", "Recfm", "Lrecl", "Blksz", "Created", "Expires"
    )?;
    for TapeDataset { number, name, created, expires, format } in tape.datasets()? {
        let [created, expires] =
            [created, expires].map(|date| date.map_or("-".into(), |date| date.to_string()));
        let [letters, record, block] = match format {
            Some(TapeFormat { format, record_length, block_length }) => {
                [format.to_string(), record_length.to_string(), block_length.to_string()]
            }
            None => ["-"; 3].map(str::to_owned),
        };
        writeln!(
            output,
            "{number:>6} {name:<17} {letters:<5} {record:>6} {block:>7}  {created:<10} {expires:<10}"
        )?;
    }
    Ok(())
}

/// Shows all files of a tape and their labels.
///
/// - `tape`: the tape.
fn map(tape: &mut Tape) -> io::Result<()> {
    let files = tape.files()?;
    let mut output = io::stdout().lock();
    writeln!(output, "Format {}\n", tape.format())?;
    writeln!(
        output,
        "{:>6} {:>9} {:>13} {:>9} {:>9}",
        "File", "Blocks", "Bytes", "Shortest", "Longest"
    )?;
    for (number, file) in (1..).zip(&files) {
        writeln!(
            output,
            "{number:>6} {:>9} {:>13} {:>9} {:>9}",
            file.blocks, file.bytes, file.shortest, file.longest
        )?;
        for label in &file.labels {
            writeln!(output, "       {}", label.as_str())?;
        }
    }
    Ok(())
}

/// Copies the files of a tape to new tapes.
///
/// - `tape`: the tape.
/// - `parts`: the name of each new file, and the number of files between tape marks after it.
/// - `format`: the format of the new tapes.
fn split(tape: &mut Tape, parts: &[String], format: &TapeFormatOptions) -> Result<()> {
    let parts = parts
        .chunks(2)
        .map(|part| {
            let count = match part.get(1) {
                None => None,
                Some(count) => Some(
                    count
                        .parse()
                        .map_err(|_| format!("the number of files {count} is not correct"))?,
                ),
            };
            Ok((Path::new(&part[0]), count))
        })
        .collect::<std::result::Result<Vec<(_, Option<u32>)>, String>>()?;
    tape.rewind();
    for (new, count) in parts {
        let files = tape.copy(new, format.into(), count).map_err(|error| describe(new, error))?;
        println!("{} is ready and has {files} files", new.display());
    }
    Ok(())
}

impl From<&TapeFormatOptions> for TapeOptions {
    fn from(options: &TapeFormatOptions) -> Self {
        Self {
            compression: options.compress.map(Into::into),
            level: options.level,
            chunk_size: options.chunk_size.map(|size| size as usize),
        }
    }
}
