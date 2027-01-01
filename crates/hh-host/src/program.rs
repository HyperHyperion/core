// SPDX-License-Identifier: QPL-1.0

//! Programs of the host that receive the data of a device.

use std::io::{self, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread;

/// A program of the host that reads the output of a device from its standard input.
#[derive(Debug)]
pub struct Program {
    child: Option<Child>,
    /// This is `None` only while the value is dropped.
    input: Option<ChildStdin>,
}

impl Program {
    /// Starts a program.
    ///
    /// - `command`: the command line for the command interpreter of the host.
    pub fn start(command: &str) -> io::Result<Self> {
        let (interpreter, option) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
        let mut child =
            Command::new(interpreter).args([option, command]).stdin(Stdio::piped()).spawn()?;
        let input = child.stdin.take();
        Ok(Self { child: Some(child), input })
    }
}

impl Write for Program {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.input.as_mut().map_or(Ok(0), |input| input.write(data))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.input.as_mut().map_or(Ok(()), Write::flush)
    }
}

impl Drop for Program {
    /// Tells the program that there are no more data. The program can then continue as long as
    /// is necessary.
    fn drop(&mut self) {
        self.input = None;
        if let Some(mut child) = self.child.take() {
            // The host keeps an entry for the program until something waits for its end.
            thread::spawn(move || child.wait());
        }
    }
}
