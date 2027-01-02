// SPDX-License-Identifier: QPL-1.0

//! The conversion of records, and the files that get them.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use hh_text::CodePage;
use hh_volume::{RecordFormat, RecordKind, RecordReader};

use crate::arguments::Conversion;
use crate::disk::{Result, describe};

/// Writes data to a new file or to the output of the program. If there is an error, the function
/// removes the file.
///
/// - `file`: the name of the new file, if the data do not go to the output.
/// - `write`: writes the data.
pub fn write_output(
    file: Option<&Path>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<()> {
    let Some(path) = file else {
        let mut output = BufWriter::new(io::stdout().lock());
        write(&mut output)?;
        return Ok(output.flush()?);
    };
    let file = File::create_new(path).map_err(|error| describe(path, error))?;
    let mut output = BufWriter::new(file);
    let result = write(&mut output)
        .and_then(|()| output.into_inner().map(drop).map_err(io::IntoInnerError::into_error));
    if let Err(error) = result {
        // The first error is more important than an error here.
        let _ = fs::remove_file(path);
        return Err(describe(path, error));
    }
    Ok(())
}

/// Converts the data of a data set.
pub struct Converter {
    conversion: Conversion,
    page: &'static CodePage,
}

impl Converter {
    /// Makes a converter.
    ///
    /// - `conversion`: the options of the user.
    /// - `page`: the character sets of the host and of the guest.
    pub fn new(conversion: Conversion, page: &'static CodePage) -> Self {
        Self { conversion, page }
    }

    /// Starts to convert a data set or a member.
    ///
    /// - `format`: the format of the records.
    /// - `record_length`: the number of bytes in a record of fixed length.
    /// - `output`: gets the converted data.
    pub fn start<'a>(
        &'a self,
        format: RecordFormat,
        record_length: usize,
        output: &'a mut dyn Write,
    ) -> ConvertingWriter<'a> {
        let records = RecordReader::with_format(format, record_length);
        let is_variable = format.kind() == RecordKind::Variable;
        ConvertingWriter { converter: self, records, is_variable, output }
    }

    /// Writes a record.
    ///
    /// - `record`: the data of the record.
    /// - `is_variable`: the records have different lengths. Without a conversion, the output then
    ///   contains the length before each record: four bytes, as on the disk.
    /// - `output`: gets the data.
    fn write(&self, record: &[u8], is_variable: bool, output: &mut dyn Write) -> io::Result<()> {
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

/// Converts the blocks of a data set, and writes their records.
pub struct ConvertingWriter<'a> {
    converter: &'a Converter,
    records: RecordReader,
    /// The records have different lengths.
    is_variable: bool,
    output: &'a mut dyn Write,
}

impl ConvertingWriter<'_> {
    /// Writes the records of a block.
    ///
    /// - `block`: the block.
    pub fn write(&mut self, block: &[u8]) -> io::Result<()> {
        let Self { converter, records, is_variable, output } = self;
        records.read(block, &mut |record| converter.write(record, *is_variable, output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
