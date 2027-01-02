// SPDX-License-Identifier: QPL-1.0

//! The parts that all devices have.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hh_channel::Outcome;
use hh_channel::{ControlUnit, DeviceLine, UnitStatus};
use hh_devices::disk::shared::DiskServer;
use hh_devices::network::LinkServer;
use hh_devices::terminal::TerminalServer;
use hh_devices::typewriter::Station;
use hh_text::CodePage;

use crate::{ConfigurationError, Groups};

/// Shows a message of a device to the operator.
pub type Notice = Arc<dyn Fn(String) + Send + Sync>;

/// The place of a device in the machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Location {
    /// The subchannel set.
    pub set: u8,
    /// The device number.
    pub number: u16,
    /// The position of the device, from zero, if one statement of the configuration has many
    /// devices.
    pub index: u16,
}

/// The properties of the machine that the devices use.
pub struct Environment<'a> {
    /// The character sets of the host and of the guest.
    pub page: &'static CodePage,
    /// The old card readers and printers accept the command `SENSE ID`. The real devices reject
    /// it.
    pub identifies_old_devices: bool,
    /// Makes the window in which the operator uses a console typewriter.
    pub station: &'a dyn Fn() -> Box<dyn Station>,
    /// The server to which the clients of the terminals connect.
    pub terminals: &'a TerminalServer,
    /// The groups of devices of the machine.
    pub groups: &'a Groups,
    /// The links with other emulators.
    pub links: &'a LinkServer,
    /// The server that gives the disks to other emulators.
    pub disks: &'a DiskServer,
    /// The place of the device.
    pub location: Location,
    /// Shows a message of the device to the operator.
    pub tell: Notice,
}

/// The class of a device, for the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceClass {
    /// Card readers.
    CardReader,
    /// Card punches.
    CardPunch,
    /// Printers.
    Printer,
    /// Consoles.
    Console,
    /// Display terminals and their printers.
    Display,
    /// Disks.
    Disk,
    /// Tape drives.
    Tape,
    /// Channel-to-channel adapters, and network adapters that operate in the same way.
    ChannelAdapter,
    /// Communications controllers and their lines.
    CommunicationLine,
    /// Network cards with data queues.
    NetworkCard,
}

impl fmt::Display for DeviceClass {
    /// Writes the abbreviation, which is the same as in Hyperion.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CardReader => "RDR",
            Self::CardPunch => "PCH",
            Self::Printer => "PRT",
            Self::Console => "CON",
            Self::Display => "DSP",
            Self::Disk => "DASD",
            Self::Tape => "TAPE",
            Self::ChannelAdapter => "CTCA",
            Self::CommunicationLine => "LINE",
            Self::NetworkCard => "OSA",
        })
    }
}

/// The reason why the device did not do the function that the operator asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelError {
    /// The device does not have the function.
    NotPossible,
    /// The device cannot start, because it did not stop.
    NotStopped,
    /// The device has an interruption that the program did not accept yet.
    Busy,
}

impl fmt::Display for PanelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotPossible => "the device does not have this function",
            Self::NotStopped => "the device is not stopped",
            Self::Busy => "the device is busy or has an interruption",
        })
    }
}

impl std::error::Error for PanelError {}

/// The side of a device that the operator sees. The operator can use it while a channel program
/// uses the device.
pub trait Panel: Send + Sync {
    /// Returns the class.
    fn class(&self) -> DeviceClass;

    /// Returns a text with the medium, the options and the state.
    fn describe(&self) -> String;

    /// Starts the device after a stop.
    fn start(&self) -> Result<(), PanelError> {
        Err(PanelError::NotPossible)
    }

    /// Stops the device. The program then gets an error that tells it to wait for the operator.
    fn stop(&self) -> Result<(), PanelError> {
        Err(PanelError::NotPossible)
    }

    /// Returns the text before each line that the operator types on this device. It is `None` if
    /// the configuration does not have it, or if the device has no keyboard.
    fn command_prefix(&self) -> Option<&str> {
        None
    }

    /// Types a line on the keyboard of the device.
    ///
    /// - `line`: the line, without the prefix.
    fn enter(&self, line: &str) -> Result<(), PanelError> {
        let _ = line;
        Err(PanelError::NotPossible)
    }
}

/// A new device.
pub struct Device {
    /// The side for the channel.
    pub unit: Box<dyn ControlUnit>,
    /// The side for the operator.
    pub panel: Box<dyn Panel>,
}

/// A type of device that the configuration can contain.
pub trait DeviceType: Sync {
    /// Returns the names, such as `3505`.
    fn names(&self) -> &'static [&'static str];

    /// Makes a device.
    ///
    /// - `name`: one of the names.
    /// - `arguments`: see [`create`](crate::create).
    /// - `line`: see [`create`](crate::create).
    /// - `environment`: see [`create`](crate::create).
    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError>;
}

/// Makes the answer to the command `SENSE ID`.
///
/// - `control_unit`: the type and the model of the control unit.
/// - `device`: the type and the model of the device.
pub(crate) fn identifier(control_unit: (u16, u8), device: (u16, u8)) -> [u8; 7] {
    let [c0, c1] = control_unit.0.to_be_bytes();
    let [d0, d1] = device.0.to_be_bytes();
    [0xFF, c0, c1, control_unit.1, d0, d1, device.1]
}

/// Returns the number in the name of a device type. For example, it is hexadecimal 3505 for
/// `3505`.
///
/// - `name`: the name.
pub(crate) fn type_number(name: &str) -> u16 {
    let digits = name.split('-').next().unwrap_or(name);
    u16::from_str_radix(digits, 16).expect("the name of a device type starts with its number")
}

/// Returns the number of a device. It is zero if the device is not part of the machine.
///
/// - `line`: the line of the device.
pub(crate) fn device_number(line: &DeviceLine) -> u16 {
    line.subchannel().map_or(0, |subchannel| subchannel.device())
}

/// Makes a function that tells the program that a device became ready. The function returns
/// false if the subchannel cannot accept the status now.
///
/// - `line`: the line of the device.
pub(crate) fn ready_signal(line: &DeviceLine) -> impl Fn() -> bool + Send + use<> {
    let line = line.clone();
    move || line.present(UnitStatus::DEVICE_END) != Outcome::Busy
}

/// Starts a device that the operator stopped, and tells the program that it is ready.
///
/// - `is_stopped`: the state of the device.
/// - `line`: the line of the device.
pub(crate) fn start(is_stopped: &mut bool, line: &DeviceLine) -> Result<(), PanelError> {
    if !*is_stopped {
        return Err(PanelError::NotStopped);
    }
    if line.present(UnitStatus::DEVICE_END) == Outcome::Busy {
        return Err(PanelError::Busy);
    }
    *is_stopped = false;
    Ok(())
}

/// Locks a device that the channel and the operator use.
///
/// - `device`: the device.
pub(crate) fn lock<T>(device: &Mutex<T>) -> MutexGuard<'_, T> {
    device.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes a text from the parts that have a condition which is true.
///
/// - `medium`: the name of the file or of the socket.
/// - `options`: the other parts.
pub(crate) fn description(medium: &str, options: &[(&str, bool)]) -> String {
    let mut text = medium.to_owned();
    for (option, _) in options.iter().filter(|(_, is_used)| *is_used) {
        text.push(' ');
        text.push_str(option);
    }
    text
}
