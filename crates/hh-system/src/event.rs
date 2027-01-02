// SPDX-License-Identifier: QPL-1.0

//! The news that the system gives to the program of the operator.

use std::fmt;

use hh_processor::Exit;

use crate::DeviceAddress;

/// Something that the operator must know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A message of the system.
    Message(String),
    /// Something was not successful.
    Error(String),
    /// A CPU cannot continue.
    Halted {
        /// The address of the CPU.
        cpu: u16,
        /// The reason.
        reason: Exit,
        /// The PSW in its storage format.
        psw: Vec<u8>,
    },
    /// The operating system sent a message to the operator, through the service processor.
    System(String),
    /// The program printed a line on a console in the window of the operator.
    Printed {
        /// The console.
        device: DeviceAddress,
        /// The line.
        text: String,
    },
    /// The program waits for a line from a console in the window of the operator.
    Asked {
        /// The console.
        device: DeviceAddress,
    },
    /// The program used the bell of a console in the window of the operator.
    Rang {
        /// The console.
        device: DeviceAddress,
    },
    /// The system ended. This is the last event.
    Ended,
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(text)
            | Self::Error(text)
            | Self::System(text)
            | Self::Printed { text, .. } => f.write_str(text),
            Self::Halted { cpu, reason, psw } => {
                let reason = match reason {
                    Exit::Wait { .. } => "is in a wait state that no interruption can end",
                    Exit::ProgramLoop => "has an endless sequence of program interruptions",
                    Exit::Unsupported(function) => {
                        write!(f, "CPU {cpu:02X} cannot do this function: {function}. PSW ")?;
                        return write_psw(f, psw);
                    }
                    _ => "stopped",
                };
                write!(f, "CPU {cpu:02X} {reason}. PSW ")?;
                write_psw(f, psw)
            }
            Self::Asked { device } => write!(f, "device {device} waits for a line"),
            Self::Rang { device } => write!(f, "device {device} rings the bell"),
            Self::Ended => f.write_str("the system ended"),
        }
    }
}

/// Writes a PSW in groups of four bytes.
///
/// - `f`: the text.
/// - `psw`: the PSW in its storage format.
pub(crate) fn write_psw(f: &mut impl fmt::Write, psw: &[u8]) -> fmt::Result {
    for (index, word) in psw.chunks(4).enumerate() {
        f.write_str(if index == 0 { "" } else { " " })?;
        word.iter().try_for_each(|byte| write!(f, "{byte:02X}"))?;
    }
    Ok(())
}

/// Receives the events of the system. Many threads call it at the same time. It must not call
/// functions of the [`Emulator`](crate::Emulator), because a CPU or a device can wait for it.
pub trait Listener: Send + Sync {
    /// Receives one event.
    ///
    /// - `event`: the event.
    fn event(&self, event: Event);
}

impl<F: Fn(Event) + Send + Sync> Listener for F {
    fn event(&self, event: Event) {
        self(event);
    }
}
