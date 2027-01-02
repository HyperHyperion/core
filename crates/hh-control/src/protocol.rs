// SPDX-License-Identifier: QPL-1.0

//! The types of the messages. They do not change when the emulator changes, because other
//! programs use them.

use std::time::SystemTime;

use hh_system::{CommandError, CommandInfo, CpuInfo, DeviceInfo, Event, HasEnded, Registers};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::log::Entry;

/// The version of the protocol.
pub const VERSION: u32 = 1;

/// A request of a client.
#[derive(Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    /// Without this value, the client does not want a response.
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// The reason why a request was not successful.
#[derive(Debug, Serialize)]
pub struct Failure {
    pub code: i32,
    pub message: String,
}

impl Failure {
    /// The line is not JSON.
    pub const NOT_JSON: i32 = -32700;
    /// The JSON is not a request.
    pub const NOT_A_REQUEST: i32 = -32600;
    /// The method does not exist.
    pub const UNKNOWN_METHOD: i32 = -32601;
    /// The parameters are not correct.
    pub const PARAMETERS: i32 = -32602;
    /// The emulator did not do the function.
    pub const NOT_DONE: i32 = 1;
    /// The client did not say `hello`, or its token is not correct.
    pub const NOT_PERMITTED: i32 = 2;
    /// The system ended.
    pub const ENDED: i32 = 3;

    /// Makes a reason.
    ///
    /// - `code`: one of the constants.
    /// - `message`: the text for the user.
    pub fn new(code: i32, message: impl ToString) -> Self {
        Self { code, message: message.to_string() }
    }
}

impl From<HasEnded> for Failure {
    fn from(error: HasEnded) -> Self {
        Self::new(Self::ENDED, error)
    }
}

impl From<CommandError> for Failure {
    fn from(error: CommandError) -> Self {
        Self::new(Self::NOT_DONE, error)
    }
}

/// The result of a request.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Result(Value),
    Error(Failure),
}

/// A response.
#[derive(Serialize)]
struct Response {
    jsonrpc: &'static str,
    id: Value,
    #[serde(flatten)]
    outcome: Outcome,
}

/// A message that is not a response.
#[derive(Serialize)]
struct Notification<T> {
    jsonrpc: &'static str,
    method: &'static str,
    params: T,
}

/// Makes the line for a message.
///
/// - `message`: the message.
fn line(message: &impl Serialize) -> String {
    // These types have only text keys. Thus no error is possible.
    serde_json::to_string(message).unwrap_or_default() + "\n"
}

/// Makes the line for a response.
///
/// - `id`: the value from the request.
/// - `result`: the result of the request.
pub fn response(id: Value, result: Result<Value, Failure>) -> String {
    let outcome = match result {
        Ok(value) => Outcome::Result(value),
        Err(failure) => Outcome::Error(failure),
    };
    line(&Response { jsonrpc: "2.0", id, outcome })
}

/// Makes the line for a message that is not a response.
///
/// - `method`: the type of the message.
/// - `params`: the data.
pub fn notification(method: &'static str, params: impl Serialize) -> String {
    line(&Notification { jsonrpc: "2.0", method, params })
}

/// Changes a PSW into text.
///
/// - `psw`: the PSW in its storage format.
fn hexadecimal(psw: &[u8]) -> String {
    psw.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// An event.
#[derive(Serialize)]
pub struct EventData {
    number: u64,
    /// The time in milliseconds after the start of the year 1970, UTC.
    time: u64,
    #[serde(rename = "type")]
    kind: &'static str,
    /// The text for the user.
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    psw: Option<String>,
}

impl From<&Entry> for EventData {
    fn from(entry: &Entry) -> Self {
        let (kind, device, cpu) = match &*entry.event {
            Event::Message(_) => ("message", None, None),
            Event::Error(_) => ("error", None, None),
            Event::System(_) => ("system", None, None),
            Event::Printed { device, .. } => ("printed", Some(device), None),
            Event::Asked { device } => ("asked", Some(device), None),
            Event::Rang { device } => ("rang", Some(device), None),
            Event::Halted { cpu, psw, .. } => ("halted", None, Some((*cpu, psw))),
            Event::Ended => ("ended", None, None),
        };
        let time = entry.time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        Self {
            number: entry.number,
            time: time.as_millis() as u64,
            kind,
            text: entry.event.to_string(),
            device: device.map(ToString::to_string),
            cpu: cpu.map(|(cpu, _)| cpu),
            psw: cpu.map(|(_, psw)| hexadecimal(psw)),
        }
    }
}

/// A CPU.
#[derive(Serialize)]
pub struct CpuData {
    cpu: u16,
    architecture: &'static str,
    started: bool,
    instructions: u64,
    psw: String,
}

impl From<CpuInfo> for CpuData {
    fn from(info: CpuInfo) -> Self {
        Self {
            cpu: info.address,
            architecture: info.architecture,
            started: info.is_operating,
            instructions: info.instructions,
            psw: hexadecimal(&info.psw),
        }
    }
}

/// The registers of a CPU. Each value is a text of hexadecimal digits, because a number in
/// JavaScript cannot contain 64 bits.
#[derive(Serialize)]
pub struct RegisterData {
    general: Vec<String>,
    control: Vec<String>,
    access: Vec<String>,
    float: Vec<String>,
    prefix: String,
}

impl From<Registers> for RegisterData {
    fn from(registers: Registers) -> Self {
        let long = |values: [u64; 16]| values.iter().map(|value| format!("{value:016X}")).collect();
        let short = |values: [u64; 16]| {
            values.iter().map(|value| format!("{:08X}", *value as u32)).collect()
        };
        let usual = |values| if registers.are_long { long(values) } else { short(values) };
        Self {
            general: usual(registers.general),
            control: usual(registers.control),
            access: short(registers.access.map(u64::from)),
            float: long(registers.float),
            prefix: format!("{:08X}", registers.prefix),
        }
    }
}

/// A device.
#[derive(Serialize)]
pub struct DeviceData {
    device: String,
    class: String,
    #[serde(rename = "type")]
    device_type: String,
    description: String,
    enabled: bool,
    /// The device is a console in the window of the operator.
    console: bool,
}

impl From<DeviceInfo> for DeviceData {
    fn from(info: DeviceInfo) -> Self {
        Self {
            device: info.address.to_string(),
            class: info.class.to_string(),
            device_type: info.device_type,
            description: info.description,
            enabled: info.is_enabled,
            console: info.prefix.is_some(),
        }
    }
}

/// An operator command.
#[derive(Serialize)]
pub struct CommandData {
    names: &'static [&'static str],
    usage: &'static str,
    summary: &'static str,
}

impl From<CommandInfo> for CommandData {
    fn from(info: CommandInfo) -> Self {
        let CommandInfo { names, usage, summary } = info;
        Self { names, usage, summary }
    }
}
