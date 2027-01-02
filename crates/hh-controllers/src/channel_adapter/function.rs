// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The functions of the command codes.

/// What a command does. Many command codes have the same function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Function {
    /// Waits until the other side sends a command.
    Prepare,
    /// Tells the program of the other side that this program wants to send.
    Control,
    Read,
    ReadBackward,
    Write,
    /// Tells the program of the other side that there are no more data.
    WriteEndOfFile,
    /// Gets the last command of the other side.
    SenseCommand,
    /// Gets the sense data.
    SenseState,
    SenseIdentifier,
    ReadConfiguration,
    NoOperation,
    ExtendedMode,
    BasicMode,
    /// This is not a command. It tells the other side that the program reset the adapter.
    Reset,
    Unknown,
}

impl Function {
    /// Returns the function of a command code.
    ///
    /// - `code`: the code.
    /// - `is_extended`: the adapter is in the extended mode.
    pub(super) fn of(code: u8, is_extended: bool) -> Self {
        match code {
            0x00 => Self::Reset,
            0x04 => Self::SenseState,
            0xC3 => Self::ExtendedMode,
            0xC4 => Self::ReadConfiguration,
            0xE3 => Self::Prepare,
            0xE4 => Self::SenseIdentifier,
            _ if code & 0x07 == 0x07 => Self::Control,
            _ if code & 0x03 == 0x02 => Self::Read,
            _ if code & 0x0F == 0x0C => Self::ReadBackward,
            // In the basic mode, this is a usual command to write.
            _ if code & 0x83 == 0x81 && is_extended => Self::WriteEndOfFile,
            _ if code & 0x03 == 0x01 => Self::Write,
            _ if code & 0x1F == 0x14 => Self::SenseCommand,
            _ if code & 0x47 == 0x03 => Self::NoOperation,
            _ if code & 0xC7 == 0x43 => Self::BasicMode,
            _ => Self::Unknown,
        }
    }

    /// Returns true if the command gets data from the other side.
    pub(super) fn is_read(self) -> bool {
        matches!(self, Self::Read | Self::ReadBackward)
    }

    /// Returns true if the command does not move data.
    pub(super) fn is_immediate(self) -> bool {
        matches!(
            self,
            Self::Prepare
                | Self::Control
                | Self::NoOperation
                | Self::ExtendedMode
                | Self::BasicMode
        )
    }
}
