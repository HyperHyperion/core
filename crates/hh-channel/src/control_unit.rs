// SPDX-License-Identifier: QPL-1.0
// DEVTYPE.H    (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from devtype.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The interface between the channel subsystem and a control unit.

use std::sync::Arc;

use crate::queue::QueueControl;
use crate::status::UnitStatus;
use crate::transfer::Transfer;

/// Command codes that most control units have.
pub mod code {
    /// Does nothing.
    pub const NO_OPERATION: u8 = 0x03;
    /// Reads the sense data.
    pub const SENSE: u8 = 0x04;
    /// Reads the type of the control unit and of the device.
    pub const SENSE_IDENTIFIER: u8 = 0xE4;
}

/// The largest number of sense bytes.
const LONGEST_SENSE: usize = 32;

/// The sense data: the details of the last error of a device.
#[derive(Clone, Debug)]
pub struct Sense {
    bytes: [u8; LONGEST_SENSE],
    length: usize,
}

impl Sense {
    /// The device does not have the command.
    pub const COMMAND_REJECT: u8 = 0x80;
    /// The operator must do something at the device.
    pub const INTERVENTION_REQUIRED: u8 = 0x40;
    /// The data to the device had an error.
    pub const BUS_OUT_CHECK: u8 = 0x20;
    /// The device has a defect.
    pub const EQUIPMENT_CHECK: u8 = 0x10;
    /// The data on the medium have an error.
    pub const DATA_CHECK: u8 = 0x08;
    /// The channel was too slow.
    pub const OVERRUN: u8 = 0x04;
    /// The control unit has an error.
    pub const CONTROL_CHECK: u8 = 0x02;
    /// The sequence of the commands is not correct.
    pub const OPERATION_CHECK: u8 = 0x01;

    /// Makes sense data that contain no error.
    ///
    /// - `length`: the number of bytes that the device supplies, not more than 32.
    pub fn new(length: usize) -> Self {
        assert!((1..=LONGEST_SENSE).contains(&length), "a device has 1 to 32 sense bytes");
        Self { bytes: [0; LONGEST_SENSE], length }
    }

    /// Returns the bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// Returns the bytes, to change them.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes[..self.length]
    }

    /// Removes the error.
    pub fn clear(&mut self) {
        self.bytes = [0; LONGEST_SENSE];
    }

    /// Replaces the sense data with one error, and returns the status for the channel.
    ///
    /// - `first`: the first byte, such as [`Sense::COMMAND_REJECT`].
    pub fn fail(&mut self, first: u8) -> UnitStatus {
        self.clear();
        self.bytes[0] = first;
        UnitStatus::FAILED
    }

    /// Returns true if the device rejected a command.
    pub fn is_command_reject(&self) -> bool {
        self.bytes[0] & Self::COMMAND_REJECT != 0
    }
}

/// A channel command, as the control unit sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    /// The command code.
    pub code: u8,
    /// The number of bytes in the command word. A data chain can add more.
    pub count: u16,
    /// The code of the command before this one in the channel program. It is `None` for the
    /// first command.
    pub previous: Option<u8>,
    /// The channel program has a command after this one.
    pub chains: bool,
}

/// The channel path to a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelPath {
    /// The type of the channel path, as `CHANNEL SUBSYSTEM CALL` reports it.
    pub kind: u8,
    /// The identifier. With `None`, it is the first byte of the device number.
    pub identifier: Option<u8>,
    /// The address of the control unit on the channel path, or zero if it has none.
    pub link_address: u16,
}

impl ChannelPath {
    /// The type for a device that the emulator supplies.
    pub const EMULATED: u8 = 0x1F;
    /// The type for a network adapter with data queues.
    pub const NETWORK: u8 = 0x11;
}

impl Default for ChannelPath {
    fn default() -> Self {
        Self { kind: Self::EMULATED, identifier: None, link_address: 0 }
    }
}

/// A control unit with one device. It executes the commands of a channel program.
///
/// The channel does one channel program at a time for each device. Different devices operate at
/// the same time, in different host threads.
pub trait ControlUnit: Send {
    /// Returns the sense data.
    fn sense(&mut self) -> &mut Sense;

    /// Executes a command that the other functions do not execute. It returns the status of
    /// the device.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus;

    /// Returns true if a command does not move data. The channel then ignores its address.
    ///
    /// - `code`: the command code.
    fn is_immediate(&self, code: u8) -> bool {
        code == code::NO_OPERATION
    }

    /// Returns the answer to the command `SENSE ID`. If it is empty, the device rejects the
    /// command.
    fn identifier(&self) -> &[u8] {
        &[]
    }

    /// Returns the channel path to the device.
    fn channel_path(&self) -> ChannelPath {
        ChannelPath::default()
    }

    /// Returns the connection between the CPUs and the device, if the device has data queues.
    fn queues(&self) -> Option<Arc<QueueControl>> {
        None
    }

    /// Prepares the device for a channel program, or for the part after a suspension.
    fn begin(&mut self) {}

    /// Releases the device after a channel program, or when the program suspends itself.
    fn end(&mut self) {}

    /// Returns the status that the device gives when the program ends the operation with the halt
    /// function. If it is `None`, the program gets no status of the device.
    fn halt_status(&self) -> Option<UnitStatus> {
        None
    }

    /// Returns the device to its initial state. The position of the medium stays the same.
    fn reset(&mut self) {
        self.sense().clear();
    }

    /// Executes the command `NO OPERATION`.
    fn no_operation(&mut self) -> UnitStatus {
        UnitStatus::COMPLETE
    }

    /// Executes the command `SENSE`.
    ///
    /// - `data`: the data of the command.
    fn read_sense(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        let sense = self.sense();
        data.put(sense.bytes());
        sense.clear();
        UnitStatus::COMPLETE
    }

    /// Selects the function for a command, and calls it. The channel calls only this function
    /// to do a command.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn perform(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        match command.code {
            code::NO_OPERATION => self.no_operation(),
            code::SENSE => self.read_sense(data),
            code::SENSE_IDENTIFIER if !self.identifier().is_empty() => {
                data.put(self.identifier());
                UnitStatus::COMPLETE
            }
            _ => {
                self.sense().clear();
                self.execute(command, data)
            }
        }
    }
}
