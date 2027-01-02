// SPDX-License-Identifier: QPL-1.0
// DASDINIT.C   (C) Copyright Roger Bowler, 1999-2012
// Translated to Rust from dasdinit.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The functions for disk images.

use std::error::Error;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hh_devices::disk::Compression;
use hh_devices::disk::block::BlockModel;
use hh_devices::disk::create::{Format, NewBlockDisk, NewDisk};
use hh_devices::disk::image::{Image, Size};
use hh_devices::disk::model::DiskType;
use hh_text::CodePage;

use crate::arguments::{DiskCommand, ImageFormat, ImageSource, Method};

/// The result of a function.
pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Does a function.
///
/// - `command`: the function and its arguments.
pub fn run(command: &DiskCommand) -> Result<()> {
    match command {
        DiskCommand::Create { file, disk_type, volume, size, alternate, format } => {
            create(file, disk_type, volume.as_deref(), *size, *alternate, format.into())
        }
        DiskCommand::Info { source } => info(source),
        DiskCommand::Check { source } => check(source),
        DiskCommand::Copy { source, new, format } => copy(source, new, format.into()),
    }
}

/// Makes an empty disk.
///
/// - `file`: the name of the file.
/// - `name`: the name of the disk type.
/// - `volume`: the name of the volume, if the disk has a label.
/// - `size`: the number of cylinders or of blocks, if it is not the usual one.
/// - `alternate`: adds the alternate cylinders.
/// - `format`: the format of the image.
fn create(
    file: &Path,
    name: &str,
    volume: Option<&str>,
    size: Option<u32>,
    alternate: bool,
    format: Format,
) -> Result<()> {
    let files = if let Some(disk_type) = DiskType::named(name) {
        let disk = NewDisk { volume, format, ..NewDisk::new(disk_type, "") };
        let added = if alternate { disk_type.model.alternate_cylinders.into() } else { 0 };
        let cylinders = size.unwrap_or(disk.cylinders + added);
        NewDisk { cylinders, ..disk }.create(file)
    } else if let Some(model) = BlockModel::named(name) {
        let disk = NewBlockDisk { volume, format, ..NewBlockDisk::new(model, "") };
        let blocks = size.unwrap_or(disk.blocks);
        NewBlockDisk { blocks, ..disk }.create(file).map(|()| vec![file.to_owned()])
    } else {
        return Err(format!("the disk type {name} does not exist").into());
    };
    report(&files.map_err(|error| describe(file, error))?);
    Ok(())
}

/// Describes a disk image.
///
/// - `source`: the disk image.
fn info(source: &ImageSource) -> Result<()> {
    let mut image = open(source)?;
    let line = |name: &str, value: &str| println!("{name:<10} {value}");
    match image.size() {
        Size::Tracks(geometry) => {
            let name = image.disk_type().map_or("unknown", DiskType::name);
            line("Type", name);
            let (cylinders, heads) = (geometry.cylinders, geometry.heads);
            line("Size", &format!("{cylinders} cylinders with {heads} tracks"));
        }
        Size::Blocks(blocks) => line("Size", &format!("{blocks} blocks")),
    }
    // A damaged disk has no label that the program can read, but it has the other properties.
    match image.volume(<&CodePage>::default()) {
        Ok(volume) => line("Volume", volume.as_deref().unwrap_or("no label")),
        Err(error) => line("Volume", &error.to_string()),
    }
    if let Some(serial) = image.serial() {
        line("Serial", &String::from_utf8_lossy(&serial));
    }
    let format = image.format();
    let method = match format.compression {
        None => "not compressed",
        Some(Compression::None) => "compressed format without compression",
        Some(Compression::Zlib) => "compressed with zlib",
        Some(Compression::Bzip2) => "compressed with bzip2",
    };
    let large = if format.is_large { ", large file" } else { "" };
    line("Format", &format!("{method}{large}"));
    line("Files", &image.file_count().to_string());
    Ok(())
}

/// Reads a complete disk image and shows each error.
///
/// - `source`: the disk image.
fn check(source: &ImageSource) -> Result<()> {
    let mut image = open(source)?;
    let mut display = Display::new();
    let errors = image.check(&mut |done, total| display.show(done, total));
    display.end();
    let name = source.file.display();
    if errors.is_empty() {
        println!("{name} is correct");
        return Ok(());
    }
    // The output can be long. Thus it goes to the standard output, where a program can read it.
    errors.iter().for_each(|error| println!("{error}"));
    Err(format!("{name} has {} errors", errors.len()).into())
}

/// Makes a copy of a disk image.
///
/// - `source`: the disk image.
/// - `new`: the name of the new file.
/// - `format`: the format of the new image.
fn copy(source: &ImageSource, new: &Path, format: Format) -> Result<()> {
    let mut image = open(source)?;
    let mut display = Display::new();
    let files = image.copy(new, format, &mut |done, total| display.show(done, total));
    display.end();
    report(&files.map_err(|error| describe(new, error))?);
    Ok(())
}

/// Opens a disk image.
///
/// - `source`: the disk image.
fn open(source: &ImageSource) -> Result<Image> {
    let image = Image::open(&source.file, source.shadow.as_deref());
    image.map_err(|error| describe(&source.file, error))
}

/// Shows the names of new files.
///
/// - `files`: the names.
pub fn report(files: &[PathBuf]) {
    files.iter().for_each(|file| println!("{} is ready", file.display()));
}

/// Adds the name of a file to an error.
///
/// - `file`: the name.
/// - `error`: the error.
pub fn describe(file: &Path, error: io::Error) -> Box<dyn Error> {
    format!("{}: {error}", file.display()).into()
}

impl From<&ImageFormat> for Format {
    fn from(format: &ImageFormat) -> Self {
        Self { is_large: format.large, compression: format.compress.map(Into::into) }
    }
}

impl From<Method> for Compression {
    fn from(method: Method) -> Self {
        match method {
            Method::None => Self::None,
            Method::Zlib => Self::Zlib,
            Method::Bzip2 => Self::Bzip2,
        }
    }
}

/// Shows on the terminal how much of the work is complete.
struct Display {
    /// The time of the last change. It is `None` if the output is not a terminal.
    last: Option<Instant>,
}

impl Display {
    /// The time between two changes.
    const INTERVAL: Duration = Duration::from_millis(200);

    /// Makes the display. It is empty until the work uses some time.
    fn new() -> Self {
        Self { last: io::stderr().is_terminal().then(Instant::now) }
    }

    /// Shows the percentage, if the last change is not recent.
    ///
    /// - `done`: the completed part of the work.
    /// - `total`: the complete work.
    fn show(&mut self, done: u32, total: u32) {
        if let Some(last) = self.last.as_mut().filter(|last| last.elapsed() >= Self::INTERVAL) {
            *last = Instant::now();
            let percent = u64::from(done) * 100 / u64::from(total.max(1));
            let _ = write!(io::stderr(), "\r{percent:3} %");
        }
    }

    /// Removes the percentage.
    fn end(&self) {
        if self.last.is_some() {
            let _ = write!(io::stderr(), "\r     \r");
        }
    }
}
