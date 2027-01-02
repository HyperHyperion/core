// SPDX-License-Identifier: QPL-1.0

//! The functions for the data sets on a disk.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use hh_text::CodePage;
use hh_volume::{
    Corrections, Dataset, Date, Member, NewVolume, RecordKind, RecordReader, Transfer, Volume,
};
use jiff::ZonedDateTime;

use crate::arguments::{Conversion, DatasetCommand, ImageSource};
use crate::disk::{Result, describe, report};

/// Does a function.
///
/// - `code_page`: the name of the code page.
/// - `command`: the function and its arguments.
pub fn run(code_page: &str, command: &DatasetCommand) -> Result<()> {
    let page = CodePage::find(code_page)
        .ok_or_else(|| format!("the code page {code_page} does not exist"))?;
    let open = |source: &ImageSource| {
        Volume::open(&source.file, source.shadow.as_deref(), page)
            .map_err(|error| describe(&source.file, error))
    };
    match command {
        DatasetCommand::List { source, pattern } => list(&mut open(source)?, pattern),
        DatasetCommand::Members { source, name } => members(&mut open(source)?, name),
        DatasetCommand::Read { source, name, conversion, output } => {
            read(&mut open(source)?, name, output.as_deref(), &Converter::new(*conversion, page))
        }
        DatasetCommand::Extract { source, name, directory, conversion, suffix } => {
            let converter = Converter::new(*conversion, page);
            extract(&mut open(source)?, name, directory, suffix, &converter)
        }
        DatasetCommand::CorrectSvclib { source } => {
            hh_volume::correct_transfers(&source.file, source.shadow.as_deref(), page)
                .map_err(|error| describe(&source.file, error))
                .and_then(|corrections| show_corrections(&corrections))
        }
        DatasetCommand::Load { layout, file, alternate, format } => {
            let today = ZonedDateTime::now();
            let options = NewVolume {
                format: format.into(),
                with_alternates: *alternate,
                created: Date { year: today.year() as u16, day: today.day_of_year() as u16 },
                page,
            };
            load(layout, file, options)
        }
    }
}

/// Shows the changes in the lists of programs. A program with a problem is an error.
///
/// - `corrections`: the results.
fn show_corrections(corrections: &Corrections) -> Result<()> {
    let Corrections { transfers, problems } = corrections;
    let changed = transfers.iter().filter(|transfer| transfer.is_wrong());
    for Transfer { from, to, old, new } in changed.clone() {
        let new = new.map_or_else(String::new, |new| new.to_string());
        println!("{from}: the address of {to} was {old}, and is now {new}");
    }
    for Transfer { from, to, .. } in transfers.iter().filter(|transfer| transfer.new.is_none()) {
        println!("{from}: the library does not have {to}");
    }
    println!("{} of {} addresses changed", changed.count(), transfers.len());
    if problems.is_empty() {
        return Ok(());
    }
    let list = problems.iter().map(|(name, reason)| format!("\n{name}: {reason}"));
    Err(format!("these programs did not change:{}", list.collect::<String>()).into())
}

/// Makes a new disk with data sets.
///
/// - `layout`: the name of the file with the description.
/// - `file`: the name of the new file.
/// - `options`: the other properties of the disk.
fn load(layout: &Path, file: &Path, options: NewVolume) -> Result<()> {
    let description = fs::read_to_string(layout)
        .and_then(|text| text.parse())
        .map_err(|error| describe(layout, error))?;
    report(&hh_volume::load(&description, file, options).map_err(|error| describe(file, error))?);
    Ok(())
}

/// Lists the data sets of a volume.
///
/// - `volume`: the volume.
/// - `pattern`: selects the names.
fn list(volume: &mut Volume, pattern: &str) -> Result<()> {
    let datasets = volume.datasets()?;
    let mut output = io::stdout().lock();
    writeln!(output, "Volume {}\n", volume.name())?;
    writeln!(
        output,
        "{:<44} {:<3} {:<5} {:>6} {:>6} {:>7} {:>7} {:>7}  {:<10} {:<10}",
        "Name",
        "Org",
        "Recfm",
        "Lrecl",
        "Blksz",
        "Tracks",
        "Used",
        "Extents",
        "Created",
        "Used last",
    )?;
    for dataset in datasets.iter().filter(|dataset| matches(pattern, &dataset.name)) {
        let date = |date: Option<Date>| date.map_or("-".into(), |date| date.to_string());
        writeln!(
            output,
            "{:<44} {:<3} {:<5} {:>6} {:>6} {:>7} {:>7} {:>7}  {:<10} {:<10}",
            dataset.name,
            dataset.organization,
            dataset.format,
            dataset.record_length,
            dataset.block_length,
            dataset.tracks(),
            dataset.used_tracks(),
            dataset.extents.len(),
            date(dataset.created),
            date(dataset.referenced),
        )?;
    }
    Ok(())
}

/// Compares a name with a pattern. Lowercase and uppercase letters are the same.
///
/// - `pattern`: the pattern. The character `*` is for any characters.
/// - `name`: the name, which has uppercase letters.
fn matches(pattern: &str, name: &str) -> bool {
    let pattern = pattern.to_uppercase();
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut name) = name.strip_prefix(start) else { return false };
    // The last part must be at the end. Each other part can be at its first position.
    let (middle, end) = rest.rsplit_once('*').unwrap_or(("", rest));
    for part in middle.split('*') {
        let Some((_, after)) = name.split_once(part) else { return false };
        name = after;
    }
    name.ends_with(end)
}

/// Lists the members of a data set.
///
/// - `volume`: the volume.
/// - `name`: the name of the data set.
fn members(volume: &mut Volume, name: &str) -> Result<()> {
    let dataset = volume.dataset(name)?;
    let mut output = io::stdout().lock();
    for member in volume.members(&dataset)? {
        let alias = if member.is_alias { " (alias)" } else { "" };
        writeln!(output, "{}{alias}", member.name)?;
    }
    Ok(())
}

/// Reads a data set or a member, and writes it to a file or to the output of the program.
///
/// - `volume`: the volume.
/// - `name`: the name of the data set, and of the member in parentheses.
/// - `file`: the name of the new file, if the data do not go to the output.
/// - `converter`: the conversion of the data.
fn read(volume: &mut Volume, name: &str, file: Option<&Path>, converter: &Converter) -> Result<()> {
    let (name, member) = match name.strip_suffix(')').and_then(|name| name.split_once('(')) {
        Some((name, member)) => (name, Some(member)),
        None => (name, None),
    };
    let dataset = volume.dataset(name)?;
    let member = member
        .map(|member| {
            let mut members = volume.members(&dataset)?.into_iter();
            members.find(|found| found.name.eq_ignore_ascii_case(member)).ok_or_else(|| {
                let reason =
                    format!("the data set {} does not have the member {member}", dataset.name);
                io::Error::new(io::ErrorKind::NotFound, reason)
            })
        })
        .transpose()?;
    match file {
        Some(file) => write_file(volume, &dataset, member.as_ref(), file, converter),
        None => {
            let mut output = BufWriter::new(io::stdout().lock());
            converter.copy(volume, &dataset, member.as_ref(), &mut output)?;
            Ok(output.flush()?)
        }
    }
}

/// Writes each member of a data set to a file.
///
/// - `volume`: the volume.
/// - `name`: the name of the data set.
/// - `directory`: the directory for the files. If it does not exist, the function makes it.
/// - `suffix`: the end of each file name.
/// - `converter`: the conversion of the data.
fn extract(
    volume: &mut Volume,
    name: &str,
    directory: &Path,
    suffix: &str,
    converter: &Converter,
) -> Result<()> {
    let dataset = volume.dataset(name)?;
    let members = volume.members(&dataset)?;
    fs::create_dir_all(directory).map_err(|error| describe(directory, error))?;
    for member in &members {
        let file = directory.join(file_name(&member.name) + suffix);
        write_file(volume, &dataset, Some(member), &file, converter)?;
    }
    println!("{} has {} new files", directory.display(), members.len());
    Ok(())
}

/// Returns the name of the file for a member. A program on the disk can write any characters to
/// a directory. Thus the function replaces each character that can have a function in the name
/// of a file with `=` and its number. It does the same with lowercase letters, because names that
/// differ only in the case can be equal to the host.
///
/// - `member`: the name of the member.
fn file_name(member: &str) -> String {
    let letters = member.bytes().map(|byte| match byte {
        b'A'..=b'Z' | b'0'..=b'9' | b'@' | b'#' | b'$' | b'-' | b'_' | b'%' => {
            char::from(byte.to_ascii_lowercase()).to_string()
        }
        _ => format!("={byte:02x}"),
    });
    letters.collect()
}

/// Writes a data set or a member to a new file. If there is an error, the function removes the
/// file.
///
/// - `volume`: the volume.
/// - `dataset`: the data set.
/// - `member`: the member, if the data set has members.
/// - `path`: the name of the file.
/// - `converter`: the conversion of the data.
fn write_file(
    volume: &mut Volume,
    dataset: &Dataset,
    member: Option<&Member>,
    path: &Path,
    converter: &Converter,
) -> Result<()> {
    let file = File::create_new(path).map_err(|error| describe(path, error))?;
    let mut output = BufWriter::new(file);
    let result = converter
        .copy(volume, dataset, member, &mut output)
        .and_then(|()| output.into_inner().map_err(io::IntoInnerError::into_error));
    if let Err(error) = result {
        // The first error is more important than an error here.
        let _ = fs::remove_file(path);
        return Err(describe(path, error));
    }
    Ok(())
}

/// Converts the data of a data set.
struct Converter {
    conversion: Conversion,
    page: &'static CodePage,
}

impl Converter {
    /// Makes a converter.
    ///
    /// - `conversion`: the options of the user.
    /// - `page`: the character sets of the host and of the guest.
    fn new(conversion: Conversion, page: &'static CodePage) -> Self {
        Self { conversion, page }
    }

    /// Reads a data set or a member, and writes the converted data.
    ///
    /// - `volume`: the volume.
    /// - `dataset`: the data set.
    /// - `member`: the member, if the data set has members.
    /// - `output`: gets the data.
    fn copy(
        &self,
        volume: &mut Volume,
        dataset: &Dataset,
        member: Option<&Member>,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let mut records = RecordReader::new(dataset);
        let is_variable = dataset.format.kind() == RecordKind::Variable;
        let mut take = |block: &[u8]| {
            records.read(block, &mut |record| self.write(record, is_variable, output))
        };
        match member {
            Some(member) => volume.read_member(dataset, member, &mut take),
            None => volume.read(dataset, &mut take),
        }
    }

    /// Writes a record.
    ///
    /// - `record`: the data of the record.
    /// - `is_variable`: the records have different lengths. Without a conversion, the output then
    ///   contains the length before each record: four bytes, as on the disk.
    /// - `output`: gets the data.
    fn write(&self, record: &[u8], is_variable: bool, output: &mut impl Write) -> io::Result<()> {
        /// The number of columns before the sequence number of a card.
        const CARD_COLUMNS: usize = 72;
        let Conversion { text, cards } = self.conversion;
        if !text && !cards {
            if is_variable {
                // A record with many parts can be longer than the field permits.
                let length = u16::try_from(record.len() + 4)
                    .map_err(|_| io::Error::other("a record has more than 65531 bytes"))?;
                output.write_all(&length.to_be_bytes())?;
                output.write_all(&[0; 2])?;
            }
            return output.write_all(record);
        }
        let length = if cards { record.len().min(CARD_COLUMNS) } else { record.len() };
        let mut line = record[..length].to_vec();
        self.page.decode(&mut line);
        output.write_all(line.trim_ascii_end())?;
        output.write_all(b"\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_selects_names() {
        let name = "SYS1.MACLIB";
        for pattern in ["sys1.maclib", "*", "SYS1.*", "*.maclib", "s*.*b", "SYS1.MACLIB*", "*1*AC*"]
        {
            assert!(matches(pattern, name), "{pattern}");
        }
        for pattern in ["SYS1", "SYS2.*", "*.MAC", "S*.X*", "*SYS1.MACLIBX", "SYS1.MACLIB*B"] {
            assert!(!matches(pattern, name), "{pattern}");
        }
    }

    #[test]
    fn the_options_select_the_conversion() {
        let page = <&CodePage>::default();
        let mut record = format!("{:72}00010000", " CARD").into_bytes();
        page.encode(&mut record);
        let convert = |text, cards, is_variable| {
            let mut output = Vec::new();
            let converter = Converter::new(Conversion { text, cards }, page);
            converter.write(&record, is_variable, &mut output).unwrap();
            output
        };
        assert_eq!(convert(false, false, false), record);
        assert_eq!(convert(false, false, true), [&[0, 84, 0, 0][..], &record].concat());
        assert_eq!(convert(true, false, true), format!("{:72}00010000\n", " CARD").as_bytes());
        assert_eq!(convert(false, true, false), b" CARD\n");
    }

    #[test]
    fn a_member_cannot_select_a_different_directory() {
        assert_eq!(file_name("IEF$@#1"), "ief$@#1");
        assert_eq!(file_name("../A\\"), "=2e=2e=2fa=5c");
        assert_eq!(file_name("%05Aa"), "%05a=61");
    }
}
