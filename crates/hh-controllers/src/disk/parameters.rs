// SPDX-License-Identifier: QPL-1.0

//! The data that the program supplies for a control command.

use hh_channel::Transfer;

use super::operation::Done;
use super::sense::Fault;

/// Reads the data of a control command. One command can contain the data of other commands.
pub(super) struct Parameters<'a, 'b> {
    /// The data that the control unit already read.
    ready: &'a [u8],
    data: &'a mut Transfer<'b>,
}

impl<'a, 'b> Parameters<'a, 'b> {
    /// Starts to read the data of a command.
    ///
    /// - `data`: the data of the command.
    pub(super) fn new(data: &'a mut Transfer<'b>) -> Self {
        Self { ready: &[], data }
    }

    /// Starts to read the data of a command that is a part of another command.
    ///
    /// - `ready`: the data that the control unit already read.
    /// - `data`: the data after them.
    pub(super) fn after(ready: &'a [u8], data: &'a mut Transfer<'b>) -> Self {
        Self { ready, data }
    }

    /// Reads bytes. It returns an error if the program does not have sufficient data.
    pub(super) fn read<const N: usize>(&mut self) -> Done<[u8; N]> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    /// Reads bytes into a buffer. It returns an error if the program does not have sufficient
    /// data.
    ///
    /// - `bytes`: the buffer to fill.
    pub(super) fn fill(&mut self, bytes: &mut [u8]) -> Done<()> {
        let (first, rest) = bytes.split_at_mut(self.ready.len().min(bytes.len()));
        let (ready, later) = self.ready.split_at(first.len());
        first.copy_from_slice(ready);
        self.ready = later;
        if self.data.take(rest) < rest.len() { Err(Fault::TOO_SHORT) } else { Ok(()) }
    }
}
