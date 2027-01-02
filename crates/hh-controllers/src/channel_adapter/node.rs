// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The adapter LCS in its mode for Systems Network Architecture.
//!
//! The program uses one device to read and to write. The first command of a channel program
//! selects the format of the blocks. A command to read does not wait. Thus the adapter tells the
//! program with the status "attention" that there are data.

use std::io;
use std::sync::Arc;

use hh_channel::{DeviceLine, Transfer, UnitStatus};
use hh_devices::network::Inbox;
use hh_devices::network::station::{NodeConnection, Start, Station};

use super::attention::Attention;
use super::function::Function;
use super::lan::failure;
use super::{Failure, LAN, Link};
use crate::ConfigurationError;
use crate::arguments::host_error;
use crate::group::Member;

/// The side of the device that is not the channel.
pub(super) struct NodeLink {
    station: Member<Station>,
    /// The position of the connection to which the device belongs.
    connection: usize,
    inbox: Arc<Inbox>,
    attention: Attention,
    start: Start,
    block: Vec<u8>,
}

impl NodeLink {
    /// Makes the side of a device.
    ///
    /// - `station`: the adapter.
    /// - `connection`: the position of the connection, which must have this mode.
    /// - `line`: the line of the device.
    pub(super) fn new(
        station: Member<Station>,
        connection: usize,
        line: &DeviceLine,
    ) -> Result<Self, ConfigurationError> {
        let node = station.node(connection).expect("the connection has the mode SNA");
        let inbox = node.inbox();
        let messages = Arc::clone(&inbox);
        let attention = Attention::new(line, move || !messages.is_empty());
        let attention = attention.map_err(host_error(LAN))?;
        let wake = attention.clone();
        node.on_data(move || wake.request());
        Ok(Self { station, connection, inbox, attention, start: Start::Single, block: Vec::new() })
    }

    /// Returns the connection.
    fn node(&self) -> NodeConnection<'_> {
        self.station.node(self.connection).expect("the connection has the mode SNA")
    }
}

impl Link for NodeLink {
    const SENSE_LENGTH: usize = 2;
    const MODEL: u8 = 0x60;

    fn begin(&mut self) {
        self.start = Start::Single;
    }

    fn end(&mut self) {
        if !self.inbox.is_empty() {
            self.attention.request();
        }
    }

    fn control(&mut self, function: Function) {
        match function {
            Function::Control => self.start = Start::Control,
            Function::SenseCommand => self.start = Start::Sense,
            // This is the first command after the program starts the adapter.
            Function::ExtendedMode => {
                self.node().reset();
                self.start = Start::Single;
            }
            _ => {}
        }
    }

    fn write(&mut self, block: &mut [u8], _: &Transfer<'_>) -> Result<(), Failure> {
        self.node().write(self.start, block).map_err(failure)
    }

    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus> {
        let mut block = std::mem::take(&mut self.block);
        self.node().read(self.start, &mut block);
        data.put(&block);
        self.block = block;
        Ok(UnitStatus::COMPLETE)
    }
}
