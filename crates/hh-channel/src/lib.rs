// SPDX-License-Identifier: QPL-1.0

//! The channel subsystem, which runs the channel programs of the guest.
//!
//! - [`ChannelSubsystem`] holds all subchannels and the queue of interruptions.
//! - [`Subchannel`] does the functions that the program requests, such as start and halt.
//! - [`ControlUnit`] is the interface to a device. This crate knows nothing about the devices.
//! - [`Transfer`] moves the data of a command between a device and main storage.
//! - [`QueueControl`] connects the CPUs to a device that exchanges data through queues.
//!
//! Host threads of this crate run the channel programs. Thus a CPU does not wait for a device.

mod area;
mod channel_set;
mod command;
mod control_unit;
mod execution;
mod flags;
mod interruption;
mod measurement;
mod path_control;
mod queue;
mod report;
mod request;
mod status;
mod subchannel;
mod subsystem;
mod transfer;
mod view;
mod workers;

pub use channel_set::ChannelSets;
pub use command::{CommandFlags, Direction};
pub use control_unit::{ChannelPath, Command, ControlUnit, Sense, code};
pub use interruption::SubchannelId;
pub use path_control::{PathControl, PathFlags};
pub use queue::{
    ActiveQueues, Indicators, InputBuffer, OutputBuffer, QueueControl, QueueError, StateChange,
};
pub use request::{Request, RequestFlags};
pub use status::{ChannelStatus, Response, StatusFlags, StatusWord, UnitStatus};
pub use subchannel::{Answer, DeviceLine, Outcome, Subchannel};
pub use subsystem::{ChannelMode, ChannelSubsystem, Interruption};
pub use transfer::Transfer;
