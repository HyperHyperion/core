// SPDX-License-Identifier: QPL-1.0

//! The complete emulated system: its configuration, its devices and its operator.
//!
//! - [`config`] reads the description of a machine from a file.
//! - [`Emulator`] is the running system. A program with a command line, a window or a network
//!   interface uses it to control the machine.
//! - A [`Listener`] receives the news for the operator.

mod automatic;
pub mod config;
mod devices;
mod emulator;
mod engine;
mod event;
mod information;
mod operator;
mod program;
mod settings;
mod symbols;
mod words;

pub use devices::{DeviceAddress, DeviceError, DeviceInfo};
pub use emulator::{Emulator, HasEnded, OrderError, StartError};
pub use event::{Event, Listener};
pub use information::{CommandInfo, CpuInfo, Registers};
pub use operator::{CommandError, Extension, Reply};
pub use program::ProgramFiles;
pub use symbols::Symbols;
pub use words::words;
