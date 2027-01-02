// SPDX-License-Identifier: QPL-1.0

//! The functions that a client can call.

use hh_system::config::Format;
use hh_system::{DeviceAddress, Emulator};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::protocol::{CommandData, CpuData, DeviceData, Failure, RegisterData};

/// The result of a method.
pub type Result = std::result::Result<Value, Failure>;

/// A method that only needs the emulator.
pub struct Method {
    /// The name in a request.
    pub name: &'static str,
    /// Does the function.
    pub function: fn(&Emulator, Value) -> Result,
}

/// The methods. `client` contains `hello` and `subscribe`, because they change the connection.
pub const METHODS: &[Method] = &[
    Method { name: "command", function: command },
    Method {
        name: "commands",
        function: |emulator, _| list::<CommandData, _>(emulator.commands()),
    },
    Method { name: "cpus", function: |emulator, _| list::<CpuData, _>(emulator.cpus()?) },
    Method { name: "registers", function: registers },
    Method { name: "devices", function: |emulator, _| list::<DeviceData, _>(emulator.devices()) },
    Method { name: "properties", function: properties },
    Method { name: "type", function: type_line },
    Method { name: "send", function: send },
];

/// Reads the parameters of a request.
///
/// - `params`: the parameters.
pub fn parameters<T: DeserializeOwned>(params: Value) -> std::result::Result<T, Failure> {
    // A request without parameters is the same as one with an empty object.
    let params = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(params).map_err(|error| Failure::new(Failure::PARAMETERS, error))
}

/// Changes data of the emulator into data of the protocol.
///
/// - `data`: the data.
fn value(data: impl Serialize) -> Result {
    serde_json::to_value(data).map_err(|error| Failure::new(Failure::NOT_DONE, error))
}

/// Changes a list of the emulator into a list of the protocol.
///
/// - `items`: the list.
fn list<T: From<I> + Serialize, I>(items: Vec<I>) -> Result {
    value(items.into_iter().map(T::from).collect::<Vec<_>>())
}

/// Does an operator command.
///
/// - `emulator`: the emulator.
/// - `params`: the command.
fn command(emulator: &Emulator, params: Value) -> Result {
    #[derive(Deserialize)]
    struct Parameters {
        line: String,
    }
    let Parameters { line } = parameters(params)?;
    value(emulator.command(&line)?)
}

/// Returns the registers of a CPU.
///
/// - `emulator`: the emulator.
/// - `params`: the address of the CPU.
fn registers(emulator: &Emulator, params: Value) -> Result {
    #[derive(Deserialize)]
    struct Parameters {
        cpu: u16,
    }
    let Parameters { cpu } = parameters(params)?;
    let registers = emulator.registers(cpu)?;
    value(RegisterData::from(registers.map_err(|error| Failure::new(Failure::NOT_DONE, error))?))
}

/// Returns the properties of the machine, with the same names as in a configuration file.
///
/// - `emulator`: the emulator.
fn properties(emulator: &Emulator, _: Value) -> Result {
    let (text, _) = emulator.properties().to_text(Format::Json);
    serde_json::from_str(&text).map_err(|error| Failure::new(Failure::NOT_DONE, error))
}

/// Types a line on a console.
///
/// - `emulator`: the emulator.
/// - `params`: the device and the text.
fn type_line(emulator: &Emulator, params: Value) -> Result {
    #[derive(Deserialize)]
    struct Parameters {
        device: String,
        text: String,
    }
    let Parameters { device, text } = parameters(params)?;
    let incorrect = |error| Failure::new(Failure::PARAMETERS, error);
    let address: DeviceAddress = device.parse().map_err(incorrect)?;
    let prefix = emulator
        .console_prefix(address)
        .ok_or_else(|| incorrect(format!("device {address} is not a console of the operator")))?;
    let result = emulator.enter(&(prefix + &text));
    result.map(|()| Value::Null).map_err(|error| Failure::new(Failure::NOT_DONE, error))
}

/// Sends a command to the operating system, through the service processor.
///
/// - `emulator`: the emulator.
/// - `params`: the command.
fn send(emulator: &Emulator, params: Value) -> Result {
    #[derive(Deserialize)]
    struct Parameters {
        text: String,
        #[serde(default)]
        urgent: bool,
    }
    let Parameters { text, urgent } = parameters(params)?;
    let result = emulator.send_command(&text, urgent);
    result.map(|()| Value::Null).map_err(|error| Failure::new(Failure::NOT_DONE, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_contains_all_methods() {
        let document = include_str!("../../../docs/CONTROL.md");
        for name in METHODS.iter().map(|method| method.name).chain(["hello", "subscribe"]) {
            assert!(document.contains(&format!("\n| `{name}` |")), "{name}");
        }
    }
}
