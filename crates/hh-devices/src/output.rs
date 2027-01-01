// SPDX-License-Identifier: QPL-1.0

//! The place where the host keeps the output of a device.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use hh_host::program::Program;
use hh_host::socket::{Flow, SocketServer};

/// The reason why a device could not write its output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    /// No program is connected to the socket of the device.
    NotReady,
    /// The host could not write the data.
    Failed,
}

/// The place for the output of a device.
pub enum Output {
    /// A file.
    File(File),
    /// A program of the host that reads the data.
    Program(Program),
    /// A program that connects to a socket.
    Socket(SocketServer),
}

impl Output {
    /// Opens a file, and makes it if it does not exist.
    ///
    /// - `path`: the path.
    /// - `appends`: keep the old data, and write the new data after them.
    pub fn file(path: &Path, appends: bool) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true);
        if appends {
            options.append(true)
        } else {
            options.write(true).truncate(true)
        };
        options.open(path).map(Self::File)
    }

    /// Starts a program that gets the data.
    ///
    /// - `command`: the command line.
    pub fn program(command: &str) -> io::Result<Self> {
        Program::start(command).map(Self::Program)
    }

    /// Opens a socket.
    ///
    /// - `address`: see [`SocketServer::bind`].
    /// - `on_connect`: see [`SocketServer::bind`].
    pub fn socket(
        address: &str,
        on_connect: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Self> {
        SocketServer::bind(address, Flow::ToClient, on_connect).map(Self::Socket)
    }

    /// Returns true if something receives the data.
    pub fn is_ready(&self) -> bool {
        match self {
            Self::Socket(server) => server.is_connected(),
            Self::File(_) | Self::Program(_) => true,
        }
    }

    /// Writes data.
    ///
    /// - `data`: the data.
    pub fn write(&mut self, data: &[u8]) -> Result<(), OutputError> {
        match self {
            Self::File(file) => file.write_all(data).map_err(|_| OutputError::Failed),
            Self::Program(program) => program.write_all(data).map_err(|_| OutputError::Failed),
            Self::Socket(server) => server.write_all(data).map_err(|_| OutputError::NotReady),
        }
    }
}
