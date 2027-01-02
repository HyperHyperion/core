// SPDX-License-Identifier: QPL-1.0

//! The functions for the files of CMS on a tape.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use hh_text::CodePage;
use hh_volume::cms::{
    CmsFile, CmsFormat, CmsItem, CmsReader, CmsWriter, Control, Entry, Statement,
};
use hh_volume::tape::TapeOptions;

use crate::arguments::CmsCommand;
use crate::converter::write_output;
use crate::disk::{Result, describe, report};
use crate::time::cms_time;

/// Does a function.
///
/// - `page`: the character sets of the host and of the guest.
/// - `command`: the function and its arguments.
pub fn run(page: &'static CodePage, command: &CmsCommand) -> Result<()> {
    match command {
        CmsCommand::List { file } => list(file, page).map_err(|error| describe(file, error)),
        CmsCommand::Load { control, file } => load(&read_control(control, page)?, file, page),
        CmsCommand::Dump { control, file, tape_command, format } => {
            let contents = if *tape_command { CmsFormat::Tape } else { CmsFormat::Vmfplc2 };
            dump(&read_control(control, page)?, file, format.into(), contents, page)?;
            report(std::slice::from_ref(file));
            Ok(())
        }
    }
}

/// Reads the control file.
///
/// - `file`: the name of the file.
/// - `page`: the character sets for the lines without a code page.
fn read_control(file: &Path, page: &'static CodePage) -> Result<Control> {
    fs::read_to_string(file)
        .and_then(|text| Control::parse(&text, page))
        .map_err(|error| describe(file, error))
}

/// Lists the files and the tape marks.
///
/// - `file`: the name of the tape.
/// - `page`: the character sets.
fn list(file: &Path, page: &'static CodePage) -> io::Result<()> {
    let mut reader = CmsReader::open(file, page)?;
    let mut output = io::stdout().lock();
    writeln!(
        output,
        "{:<8} {:<8} {:<4} {:<5} {:>6} {:>8} {:>8}  Changed",
        "Name", "Type", "Mode", "Recfm", "Lrecl", "Records", "Blocks"
    )?;
    while let Some(item) = reader.next()? {
        match item {
            CmsItem::File(CmsFile { name, file_type, mode, modified, records }) => writeln!(
                output,
                "{name:<8} {file_type:<8} {mode:<4} {:<5} {:>6} {:>8} {:>8}  {modified}",
                if records.is_fixed() { "F" } else { "V" },
                records.record_length(),
                records.count(),
                records.units(),
            )?,
            CmsItem::Mark => writeln!(output, "(tape mark)")?,
            CmsItem::Unknown => {}
        }
    }
    Ok(())
}

/// Writes files of a tape to new files of the host. An entry of the control file is for one file
/// of the tape. If no file is for an entry, this is an error.
///
/// - `control`: the control file.
/// - `file`: the name of the tape.
/// - `page`: the character sets.
fn load(control: &Control, file: &Path, page: &'static CodePage) -> Result<()> {
    let mut entries: Vec<&Entry> = control.entries().collect();
    let mut reader = CmsReader::open(file, page).map_err(|error| describe(file, error))?;
    while let Some(item) = reader.next().map_err(|error| describe(file, error))? {
        let loaded = match item {
            CmsItem::File(loaded) => loaded,
            CmsItem::Mark => continue,
            CmsItem::Unknown => {
                eprintln!("{}: a block is not a part of a file", file.display());
                continue;
            }
        };
        let Some(position) = entries.iter().position(|entry| entry.is_for(&loaded)) else {
            continue;
        };
        let entry = entries.remove(position);
        write_output(Some(&entry.path), |output| entry.write(&loaded.records, output))?;
        report(std::slice::from_ref(&entry.path));
    }
    if entries.is_empty() {
        return Ok(());
    }
    let names: Vec<_> =
        entries.iter().map(|entry| format!("{} {}", entry.name, entry.file_type)).collect();
    Err(format!("the tape does not have these files: {}", names.join(", ")).into())
}

/// Makes a tape from files of the host.
///
/// - `control`: the control file.
/// - `file`: the name of the new tape.
/// - `options`: the format of the new file.
/// - `format`: the format of the contents.
/// - `page`: the character sets.
fn dump(
    control: &Control,
    file: &Path,
    options: TapeOptions,
    format: CmsFormat,
    page: &'static CodePage,
) -> Result<()> {
    CmsWriter::create(file, options, format, page, |writer| {
        for statement in &control.statements {
            match statement {
                Statement::Mark => writer.write_mark()?,
                Statement::File(entry) => {
                    let (file, truncated) = read_file(entry).map_err(|error| {
                        io::Error::new(error.kind(), format!("{}: {error}", entry.path.display()))
                    })?;
                    writer.write(&file)?;
                    if truncated != 0 {
                        let path = entry.path.display();
                        eprintln!("{path}: {truncated} lines are too long and lost their end");
                    }
                }
            }
        }
        Ok(())
    })
    .map_err(|error| describe(file, error))
}

/// Reads a file of the host. Returns the file and the number of lines that are too long.
///
/// - `entry`: the description of the file.
fn read_file(entry: &Entry) -> io::Result<(CmsFile, usize)> {
    let (records, truncated) = entry.read()?;
    let file = CmsFile {
        name: entry.name.clone(),
        file_type: entry.file_type.clone(),
        mode: entry.mode.clone(),
        modified: cms_time(fs::metadata(&entry.path)?.modified()?),
        records,
    };
    Ok((file, truncated))
}
