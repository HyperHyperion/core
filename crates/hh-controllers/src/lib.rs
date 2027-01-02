// SPDX-License-Identifier: QPL-1.0

//! The control units, which connect the devices to the channels.
//!
//! [`create`] makes a device from the text of a configuration file. The name of a device type,
//! such as `3505`, selects the control unit. The Cargo features of this crate select the types
//! that are part of the program.

// A program that does not have all device types does not use all helper functions.
#[cfg_attr(not(feature = "all-devices"), allow(dead_code))]
mod arguments;
#[cfg(feature = "block-disk")]
mod block_disk;
#[cfg(feature = "card-punch")]
mod card_punch;
#[cfg(feature = "card-reader")]
mod card_reader;
#[cfg(feature = "channel-adapter")]
mod channel_adapter;
#[cfg(feature = "communication-adapter")]
mod communication_adapter;
#[cfg(feature = "communication-controller")]
mod communication_controller;
#[cfg_attr(not(feature = "all-devices"), allow(dead_code))]
mod device;
#[cfg(feature = "disk")]
mod disk;
#[cfg(any(feature = "block-disk", feature = "disk"))]
mod disk_image;
#[cfg(feature = "display")]
mod display;
#[cfg_attr(not(feature = "all-devices"), allow(dead_code))]
mod group;
#[cfg(feature = "network-card")]
mod network_card;
#[cfg(feature = "printer")]
mod printer;
#[cfg(feature = "tape")]
mod tape;
#[cfg(any(feature = "display", feature = "typewriter"))]
mod terminal;
#[cfg(feature = "typewriter")]
mod typewriter;

pub use arguments::ConfigurationError;
pub use device::{
    Device, DeviceClass, DeviceType, Environment, Location, Notice, Panel, PanelError,
};
pub use group::Groups;
pub use hh_devices::disk::shared::{DEFAULT_PORT as SHARED_DISK_PORT, DiskServer};
pub use hh_devices::network::LinkServer;
pub use hh_devices::terminal::{Logo, TerminalServer};
pub use hh_devices::typewriter::Station;

use hh_channel::DeviceLine;

/// The device types that are part of the program.
const DEVICE_TYPES: &[&dyn DeviceType] = &[
    #[cfg(feature = "block-disk")]
    &block_disk::BlockDiskType,
    #[cfg(feature = "card-punch")]
    &card_punch::CardPunchType,
    #[cfg(feature = "card-reader")]
    &card_reader::CardReaderType,
    #[cfg(feature = "channel-adapter")]
    &channel_adapter::ChannelAdapterType,
    #[cfg(feature = "communication-adapter")]
    &communication_adapter::CommunicationAdapterType,
    #[cfg(feature = "communication-controller")]
    &communication_controller::CommunicationControllerType,
    #[cfg(feature = "disk")]
    &disk::TrackDiskType,
    #[cfg(feature = "display")]
    &display::DisplayType,
    #[cfg(feature = "network-card")]
    &network_card::NetworkCardType,
    #[cfg(feature = "printer")]
    &printer::PrinterType,
    #[cfg(feature = "tape")]
    &tape::TapeType,
    #[cfg(feature = "typewriter")]
    &typewriter::TerminalTypewriterType,
    #[cfg(feature = "typewriter")]
    &typewriter::WindowTypewriterType,
];

/// Returns the names of all device types.
pub fn device_names() -> impl Iterator<Item = &'static str> {
    DEVICE_TYPES.iter().flat_map(|device_type| device_type.names()).copied()
}

/// Makes a device. Give the result to `ChannelSubsystem::attach`, together with the line.
///
/// - `name`: the name of the device type, such as `3505`. Lowercase and uppercase letters are
///   the same.
/// - `arguments`: the arguments from the configuration, such as the name of a file.
/// - `line`: the line that the device uses to ask for attention.
/// - `environment`: the properties of the machine that the devices use.
pub fn create(
    name: &str,
    arguments: &[String],
    line: &DeviceLine,
    environment: &Environment<'_>,
) -> Result<Device, ConfigurationError> {
    for device_type in DEVICE_TYPES {
        for known in device_type.names() {
            if known.eq_ignore_ascii_case(name) {
                return device_type.create(known, arguments, line, environment);
            }
        }
    }
    Err(ConfigurationError::UnknownType(name.to_owned()))
}
