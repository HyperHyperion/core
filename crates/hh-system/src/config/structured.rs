// SPDX-License-Identifier: QPL-1.0

//! The formats that have a structure: TOML, YAML and JSON.

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Action, ClockProperties, ConfigErrors, ConsoleProperties, DeviceConfig, DeviceNumbers, Format,
    MachineConfig, MachineProperties, Place, SharingProperties, Step, failure, read_text,
    schema::Text, text,
};
use crate::Symbols;

/// The configuration of a machine.
#[derive(Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Contents {
    /// The address of the JSON Schema. Only an editor uses it.
    #[serde(rename = "$schema", skip_serializing)]
    _schema: Option<String>,
    /// The commands before the system attaches the devices.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
    /// The commands after the system attached the devices.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    start_commands: Vec<String>,
    #[serde(skip_serializing_if = "is_default")]
    machine: MachineProperties,
    #[serde(skip_serializing_if = "is_default")]
    clock: ClockProperties,
    #[serde(skip_serializing_if = "is_default")]
    console: ConsoleProperties,
    #[serde(skip_serializing_if = "is_default")]
    sharing: SharingProperties,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    /// The devices.
    device: Vec<DeviceEntry>,
}

/// One device, or more.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeviceEntry {
    /// The device number: 4 hexadecimal digits. It can also be a range or a list.
    #[serde(deserialize_with = "text::read")]
    #[schemars(with = "Text<DeviceNumbers>")]
    number: String,
    /// The number of devices. Their numbers follow the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 256))]
    count: Option<u32>,
    /// The device type, such as `3390`.
    #[serde(rename = "type", deserialize_with = "text::read")]
    device_type: String,
    /// The arguments of the device type, such as the name of a file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<String>,
}

/// Returns true if a part has no data.
///
/// - `part`: the part.
fn is_default<T: Default + PartialEq>(part: &T) -> bool {
    *part == T::default()
}

/// Reads a file.
///
/// - `path`: the name of the file.
/// - `format`: the format.
/// - `symbols`: the values of the symbols.
pub(super) fn load(
    path: &Path,
    format: Format,
    symbols: &Symbols,
) -> Result<MachineConfig, ConfigErrors> {
    let place = Place { file: path.to_owned(), line: None };
    let file = read_text(path).map_err(|error| failure(place.clone(), error))?;
    read(&file, format, symbols, &place).map_err(|error| failure(place, error))
}

/// Reads the text of a file.
///
/// - `file`: the text.
/// - `format`: the format.
/// - `symbols`: the values of the symbols.
/// - `place`: the position that the steps get.
fn read(
    file: &str,
    format: Format,
    symbols: &Symbols,
    place: &Place,
) -> Result<MachineConfig, String> {
    let contents: Contents = match format {
        Format::Json => serde_json::from_str(file).map_err(|error| error.to_string()),
        Format::Yaml => serde_saphyr::from_str(file).map_err(|error| error.to_string()),
        _ => toml::from_str(file).map_err(|error| error.to_string()),
    }?;
    let mut actions = Vec::new();
    let command = |text: String| Action::Command(symbols.resolve(&text));
    actions.extend(contents.commands.into_iter().map(command));
    for device in contents.device {
        let numbers: DeviceNumbers = device.number.parse()?;
        let numbers = match device.count {
            Some(count) => numbers.with_count(count)?,
            None => numbers,
        };
        let arguments = device.args.iter().map(|argument| symbols.resolve(argument)).collect();
        let device_type = device.device_type;
        actions.push(Action::Attach(DeviceConfig { numbers, device_type, arguments }));
    }
    actions.extend(contents.start_commands.into_iter().map(command));
    let step = |action| Step { place: place.clone(), action };
    Ok(MachineConfig {
        machine: contents.machine,
        clock: contents.clock,
        console: contents.console,
        sharing: contents.sharing,
        steps: actions.into_iter().map(step).collect(),
    })
}

/// Writes a configuration. The result also has messages about the parts that changed.
///
/// - `config`: the configuration.
/// - `format`: the format.
pub(super) fn write(config: &MachineConfig, format: Format) -> (String, Vec<String>) {
    let mut contents = Contents {
        machine: config.machine.clone(),
        clock: config.clock.clone(),
        console: config.console.clone(),
        sharing: config.sharing.clone(),
        ..Contents::default()
    };
    let mut notes = Vec::new();
    for (position, step) in config.steps.iter().enumerate() {
        let is_attach = |step: &Step| matches!(step.action, Action::Attach(_));
        match &step.action {
            Action::Attach(device) => contents.device.push(entry(device)),
            Action::Command(command) if config.steps[position..].iter().any(is_attach) => {
                if !contents.device.is_empty() {
                    notes.push(format!(
                        "the command \"{command}\" was between two devices, and is now before \
                         all devices"
                    ));
                }
                contents.commands.push(command.clone());
            }
            Action::Command(command) => contents.start_commands.push(command.clone()),
        }
    }
    const CORRECT: &str = "the format can show all configurations";
    let text = match format {
        Format::Json => serde_json::to_string_pretty(&contents).expect(CORRECT) + "\n",
        Format::Yaml => serde_saphyr::to_string(&contents).expect(CORRECT),
        _ => toml::to_string_pretty(&contents).expect(CORRECT),
    };
    (text, notes)
}

/// Makes the entry for a device.
///
/// - `device`: the device.
fn entry(device: &DeviceConfig) -> DeviceEntry {
    let (number, count) = match device.numbers.single_range() {
        Some((first, count)) if device.numbers.channel_set == 0 => {
            (format!("{first:04X}"), (count != 1).then_some(count))
        }
        _ => (device.numbers.to_string(), None),
    };
    DeviceEntry {
        number,
        count,
        device_type: device.device_type.clone(),
        args: device.arguments.clone(),
    }
}
