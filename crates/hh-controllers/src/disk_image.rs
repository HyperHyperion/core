// SPDX-License-Identifier: QPL-1.0

//! The parts that all disks have: the options of a disk image, and the side for the operator.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hh_devices::disk::Access;
use hh_devices::disk::shared::{RemoteAddress, RemoteStore};

use crate::arguments::Argument;
use crate::device::lock;
use crate::{ConfigurationError, DeviceClass, Environment, Panel};

/// The options of a disk image.
#[derive(Default)]
pub(crate) struct ImageOptions {
    pub(crate) access: Access,
    /// The name of the shadow files.
    pub(crate) shadows: Option<PathBuf>,
    /// The address of the disk, if a different emulator has it.
    pub(crate) remote: Option<RemoteAddress>,
    /// The level of the compression for a disk of a different emulator. Zero is no compression.
    level: u32,
}

impl ImageOptions {
    /// Prepares the usual options of a disk.
    ///
    /// - `name`: the name of the file, or the address of a disk of a different emulator. A file
    ///   that exists has the priority.
    /// - `environment`: the properties of the machine.
    pub(crate) fn new(name: &str, environment: &Environment<'_>) -> Self {
        let remote = RemoteAddress::parse(name, environment.location.number)
            .filter(|_| !Path::new(name).exists());
        Self { remote, ..Self::default() }
    }

    /// Connects to a disk of a different emulator.
    ///
    /// - `address`: the address of the disk.
    /// - `has_blocks`: the disk has blocks, and not tracks.
    pub(crate) fn connect(
        &self,
        address: &RemoteAddress,
        has_blocks: bool,
    ) -> Result<RemoteStore, ConfigurationError> {
        let level = Some(self.level).filter(|level| *level != 0);
        RemoteStore::open(address.clone(), has_blocks, level).map_err(|error| {
            let RemoteAddress { host, port, device } = address;
            ConfigurationError::Unreachable { name: format!("{host}:{port}:{device:04X}"), error }
        })
    }

    /// Reads an argument. The result is false if the argument is not an option of a disk image.
    ///
    /// - `argument`: the argument.
    pub(crate) fn accept(&mut self, argument: Argument<'_>) -> Result<bool, ConfigurationError> {
        if let Some(level) = argument.value("comp").filter(|_| self.remote.is_some()) {
            self.level = argument.number(level, |level| level <= 9)?;
            return Ok(true);
        }
        if let Some(name) = argument.value("sf").filter(|_| self.remote.is_none()) {
            self.shadows = Some(name.trim_matches('"').into());
            return Ok(true);
        }
        match argument.text.to_ascii_lowercase().as_str() {
            "readonly" | "rdonly" | "ro" => self.access = Access::ReadOnly,
            "fakewrite" | "fakewrt" | "fw" => {
                if self.access == Access::ReadWrite {
                    return Err(argument.error("the argument \"readonly\" must be before it"));
                }
                self.access = Access::PretendsToWrite;
            }
            // The disk always reads complete tracks, and writes only the changes. Thus these
            // options of Hyperion have no effect.
            "lazywrite" | "nolazywrite" | "fulltrackio" | "nofulltrackio" | "fulltrkio"
            | "nofulltrkio" | "ftio" | "noftio" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// The last error that the host reported. The operator can see it.
#[derive(Clone, Default)]
pub(crate) struct HostError(Arc<Mutex<Option<String>>>);

impl HostError {
    /// Keeps the text of an error for the operator.
    ///
    /// - `error`: the error.
    pub(crate) fn keep(&self, error: &io::Error) {
        *lock(&self.0) = Some(error.to_string());
    }
}

/// The side of a disk for the operator.
pub(crate) struct DiskPanel {
    description: String,
    error: HostError,
}

impl DiskPanel {
    /// Makes the side for the operator.
    ///
    /// - `description`: the image and its options.
    /// - `error`: receives the errors of the host.
    pub(crate) fn new(description: String, error: HostError) -> Self {
        Self { description, error }
    }
}

impl Panel for DiskPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::Disk
    }

    fn describe(&self) -> String {
        match &*lock(&self.error.0) {
            Some(error) => format!("{} (error: {error})", self.description),
            None => self.description.clone(),
        }
    }
}
