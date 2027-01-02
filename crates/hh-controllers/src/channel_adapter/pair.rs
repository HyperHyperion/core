// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The adapter CTCT, which connects the program to a different emulator through TCP.

use std::io;
use std::sync::Arc;

use hh_channel::{Transfer, UnitStatus};
use hh_devices::network::block::{self, OVERHEAD};
use hh_devices::network::{Pair, resolve};
use hh_host::acceptor::is_temporary;

use super::{AdapterUnit, LONGEST_BLOCK, PacketLink, Packets};
use crate::arguments::{Argument, host_error};
use crate::{ConfigurationError, Device, DeviceClass, Environment, Panel};

/// Makes the device from its arguments: the port of this side, the address of the other side,
/// its port, and the largest number of bytes in a packet.
///
/// - `arguments`: the arguments.
/// - `environment`: the properties of the machine that the devices use.
pub(super) fn create(
    arguments: &[String],
    environment: &Environment<'_>,
) -> Result<Device, ConfigurationError> {
    let arguments: Vec<_> = Argument::all(arguments, 0).collect();
    let [local, address, remote, mtu] = arguments[..] else {
        return Err(match arguments.get(4) {
            Some(argument) => argument.unknown(),
            None => ConfigurationError::Missing("a port, an address, a port or an MTU"),
        });
    };
    let port = |argument: Argument<'_>| {
        argument.number::<u16>(argument.text, |port| (1024..=65534).contains(&port))
    };
    let (local, remote) = (port(local)?, port(remote)?);
    let mtu = mtu.number::<usize>(mtu.text, |mtu| (46..=0x1_0000).contains(&mtu))?;
    let mtu = mtu.min(LONGEST_BLOCK - OVERHEAD);
    let name = format!("{}:{remote}", address.text);
    let pair = resolve(address.text, remote)
        .and_then(|remote| Pair::open(local, remote))
        .map_err(host_error(&name))?;
    let pair = Arc::new(pair);
    let link = PairLink { pair: Arc::clone(&pair), packet: vec![0; mtu], block: Vec::new() };
    let link = Packets::new(link, environment);
    Ok(Device {
        unit: Box::new(AdapterUnit::new(link, false, environment)),
        panel: Box::new(PairPanel { pair, name }),
    })
}

/// The connection with the other emulator.
///
/// The connection has no marks between the packets, the same as in Hyperion. Thus a packet can
/// contain the data of more than one packet of the other side.
struct PairLink {
    pair: Arc<Pair>,
    packet: Vec<u8>,
    block: Vec<u8>,
}

impl PacketLink for PairLink {
    fn is_ready(&self) -> bool {
        self.pair.is_connected()
    }

    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        self.pair.write_all(packet)
    }

    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus> {
        let length = loop {
            match self.pair.read(&mut self.packet) {
                Ok(length) => break length,
                Err(error) if !is_temporary(&error) => return Err(error),
                Err(_) if data.is_stopped() => return Ok(UnitStatus::COMPLETE),
                Err(_) => {}
            }
        };
        self.block.clear();
        block::append(&mut self.block, &self.packet[..length]);
        // The number zero tells that the data have no other block.
        self.block.extend([0; 2]);
        data.put(&self.block);
        Ok(UnitStatus::COMPLETE)
    }
}

/// The side for the operator.
struct PairPanel {
    pair: Arc<Pair>,
    name: String,
}

impl Panel for PairPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::ChannelAdapter
    }

    fn describe(&self) -> String {
        let state = if self.pair.is_connected() { "connected" } else { "not connected" };
        format!("CTCT {} ({state})", self.name)
    }
}
