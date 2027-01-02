// SPDX-License-Identifier: QPL-1.0

//! The connection with the program that started this one.

use std::io::{self, Read, Write, stdin, stdout};
use std::net::IpAddr;

use crate::acceptor::Stream;

/// The standard input and the standard output, as one connection.
pub struct StandardStream;

impl Stream for StandardStream {
    /// Reads data. This function waits without a limit.
    fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        stdin().lock().read(data)
    }

    fn write_all(&self, data: &[u8]) -> io::Result<()> {
        let mut output = stdout().lock();
        output.write_all(data)?;
        output.flush()
    }

    /// Has no effect, because the host closes both at the end of the program.
    fn close(&self) {}

    fn peer(&self) -> Option<IpAddr> {
        None
    }

    fn make_interactive(&self) -> io::Result<()> {
        Ok(())
    }
}
