// SPDX-License-Identifier: QPL-1.0

//! The configuration of a machine.
//!
//! A [`MachineConfig`] is the same for each format of the file. The module `hyperion` reads and
//! writes the statements of Hyperion. The module `structured` reads and writes TOML, YAML and
//! JSON. The module `schema` makes the JSON Schema of these three formats.

mod hyperion;
mod schema;
mod structured;
mod text;
mod value;

use std::fmt;
use std::path::{Path, PathBuf};

use hh_machine::Architecture;
use hh_text::symbols::resolve;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Symbols;
use schema::Text;
pub use value::{DeviceNumbers, Hexadecimal, Name, PartitionNumber, StorageSize, TimeZone};

/// The properties of the machine. A property without a value has its default value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct MachineProperties {
    /// The architecture.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Architecture>")]
    pub architecture: Option<Architecture>,
    /// The number of CPUs at the start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u16>,
    /// The largest number of CPUs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cpus: Option<u16>,
    /// The size of main storage. Without a letter, the number is in megabytes.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<StorageSize>")]
    pub main_storage: Option<StorageSize>,
    /// The size of expanded storage. Without a letter, the number is in megabytes.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<StorageSize>")]
    pub expanded_storage: Option<StorageSize>,
    /// The serial number of the CPU: up to 6 hexadecimal digits.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Hexadecimal<6>>")]
    pub serial: Option<Hexadecimal<6>>,
    /// The type of the CPU, such as `3090`.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Hexadecimal<4>>")]
    pub model: Option<Hexadecimal<4>>,
    /// The version code of the CPU: 2 hexadecimal digits.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Hexadecimal<2>>")]
    pub version: Option<Hexadecimal<2>>,
    /// A z/Architecture CPU also shows the version code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub always_has_version: Option<bool>,
    /// The name of the manufacturer.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Name<16>>")]
    pub manufacturer: Option<Name<16>>,
    /// The name of the model.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Name<16>>")]
    pub model_name: Option<Name<16>>,
    /// The plant that made the machine.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<Name<4>>")]
    pub plant: Option<Name<4>>,
    /// The number of the logical partition, or `BASIC`.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<PartitionNumber>")]
    pub partition: Option<PartitionNumber>,
    /// The name of the logical partition.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition_name: Option<String>,
    /// The parameter for the program that starts first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_parameter: Option<String>,
    /// The character sets of the host and of the guest, such as `819/1047`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_page: Option<String>,
    /// The old card readers and printers accept the command `SENSE ID`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_sense_id: Option<bool>,
}

/// The properties of the time-of-day clock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ClockProperties {
    /// The year in which the clock starts from zero: 1900 or 1960.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u16>,
    /// The difference between the year of the guest and that of the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_offset: Option<i16>,
    /// The difference between the time of the guest and UTC.
    #[serde(with = "text::optional", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Text<TimeZone>")]
    pub time_zone: Option<TimeZone>,
}

/// The properties of the server for the consoles and the terminals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ConsoleProperties {
    /// The address of the host at which the server accepts clients. If it is not given, the
    /// server accepts clients at all addresses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The TCP port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The file with the first screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<PathBuf>,
}

/// The properties of the server that gives the disks of this machine to other emulators.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SharingProperties {
    /// The address of the host at which the server accepts clients. If it is not given, the
    /// server accepts clients at all addresses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The TCP port. If it is zero or not given, there is no server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// One or more devices that have the same properties.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceConfig {
    /// The device numbers.
    pub numbers: DeviceNumbers,
    /// The name of the device type, such as `3390`.
    pub device_type: String,
    /// The arguments, such as the name of a file.
    pub arguments: Vec<String>,
}

impl DeviceConfig {
    /// Returns the number of each device, and its arguments. The symbols for a device, such as
    /// `$(CUU)`, have their values in the arguments.
    pub fn devices(&self) -> impl Iterator<Item = (u16, Vec<String>)> {
        let set = self.numbers.channel_set;
        self.numbers.iter().map(move |number| {
            let value = |name: &str| match name {
                "CUU" => Some(format!("{number:03X}")),
                "CCUU" | "DEVN" => Some(format!("{number:04X}")),
                "CSS" => Some(set.to_string()),
                _ => None,
            };
            (number, self.arguments.iter().map(|argument| resolve(argument, value)).collect())
        })
    }
}

/// One thing that the system does when it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Attaches devices.
    Attach(DeviceConfig),
    /// Does an operator command.
    Command(String),
}

/// An action, and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The position in the file.
    pub place: Place,
    /// The action.
    pub action: Action,
}

/// The configuration of a machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineConfig {
    /// The properties of the machine.
    pub machine: MachineProperties,
    /// The properties of the time-of-day clock.
    pub clock: ClockProperties,
    /// The properties of the server for the consoles and the terminals.
    pub console: ConsoleProperties,
    /// The properties of the server that gives the disks to other emulators.
    pub sharing: SharingProperties,
    /// The devices and the commands, in the sequence in which the system does them. This is
    /// after all properties have their values.
    pub steps: Vec<Step>,
}

/// A position in a configuration file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The name of the file.
    pub file: PathBuf,
    /// The number of the line, if it is known.
    pub line: Option<usize>,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        self.line.map_or(Ok(()), |line| write!(f, ", line {line}"))
    }
}

/// A message about a configuration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The position in the file.
    pub place: Place,
    /// The message.
    pub text: String,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.text)
    }
}

/// The errors in a configuration. There is at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigErrors(pub Vec<Note>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        self.0.iter().try_for_each(|note| {
            write!(f, "{separator}{note}")?;
            separator = "\n";
            Ok(())
        })
    }
}

impl std::error::Error for ConfigErrors {}

/// The format of a configuration file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The statements of Hyperion.
    Hyperion,
    /// TOML.
    Toml,
    /// YAML.
    Yaml,
    /// JSON.
    Json,
}

impl Format {
    /// Returns the format of a file. The name of the file shows the format.
    ///
    /// - `path`: the name of the file.
    pub fn of(path: &Path) -> Self {
        let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
        match extension.to_str() {
            Some("toml") => Self::Toml,
            Some("yaml" | "yml") => Self::Yaml,
            Some("json") => Self::Json,
            _ => Self::Hyperion,
        }
    }
}

impl MachineConfig {
    /// Reads a configuration file. The result also has messages about conditions that are not
    /// errors.
    ///
    /// - `path`: the name of the file. It also shows the format.
    /// - `symbols`: the values of the symbols in the file. A Hyperion file can define more.
    pub fn load(path: &Path, symbols: &Symbols) -> Result<(Self, Vec<Note>), ConfigErrors> {
        match Format::of(path) {
            Format::Hyperion => hyperion::load(path, symbols),
            format => structured::load(path, format, symbols).map(|config| (config, Vec::new())),
        }
    }

    /// Reads a configuration file and writes it in a different format. The result also has
    /// messages about the parts that the new file does not contain.
    ///
    /// - `path`: the name of the file.
    /// - `format`: the new format.
    /// - `symbols`: the values of the symbols in the file.
    pub fn convert(
        path: &Path,
        format: Format,
        symbols: &Symbols,
    ) -> Result<(String, Vec<String>), ConfigErrors> {
        let (config, notes) = Self::load(path, symbols)?;
        let (text, losses) = config.to_text(format);
        let mut notes: Vec<_> = notes.iter().map(Note::to_string).chain(losses).collect();
        // The file was readable before. If it is not readable now, only these messages are absent.
        let old = read_text(path).unwrap_or_default();
        let mut lines = old.lines().map(str::trim_start);
        if Format::of(path) != Format::Json && lines.any(is_comment) {
            notes.push("the new file does not contain the comments".to_owned());
        }
        if old.contains("$(") || old.contains("${") {
            notes.push("the new file contains the values of the symbols at this time".to_owned());
        }
        Ok((text, notes))
    }

    /// Returns the JSON Schema of the formats TOML, YAML and JSON.
    pub fn schema() -> String {
        schema::text::<structured::Contents>()
    }

    /// Writes the configuration as the text of a file. The result also has messages about the
    /// parts that the format cannot show.
    ///
    /// - `format`: the format.
    pub fn to_text(&self, format: Format) -> (String, Vec<String>) {
        match format {
            Format::Hyperion => hyperion::write(self),
            _ => structured::write(self, format),
        }
    }
}

/// Returns true if a line is a comment.
///
/// - `line`: the line, without spaces at the start.
fn is_comment(line: &str) -> bool {
    line.starts_with('#') || line.starts_with("* ")
}

/// Makes the result for one error.
///
/// - `place`: the position in the file.
/// - `error`: the error.
fn failure(place: Place, error: impl fmt::Display) -> ConfigErrors {
    ConfigErrors(vec![Note { place, text: error.to_string() }])
}

/// Reads the text of a file. If the file is not in UTF-8, each byte is one Latin-1 character.
///
/// - `path`: the name of the file.
fn read_text(path: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8(std::fs::read(path)?)
        .unwrap_or_else(|error| error.as_bytes().iter().copied().map(char::from).collect()))
}
