// SPDX-License-Identifier: QPL-1.0
// CTC_CTCI.C   (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright James A. Pierson, 2002-2009
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright Fritz Elfert, 2001-2009
// Translated to Rust from ctc_ctci.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The adapter CTCI, which connects the program to the network of the host.
//!
//! The adapter is a group of two devices. The program reads from the first one and writes to the
//! second one.

use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use hh_channel::{Transfer, UnitStatus};
use hh_devices::network::block::{self, OVERHEAD};
use hh_devices::network::{AdapterConfig, HostNetwork, Inbox, Layer};

use super::{AdapterUnit, HOST, LONGEST_BLOCK, Link};
use crate::arguments::{Argument, Options, Switch, host_error};
use crate::group::{Member, Shared};
use crate::{ConfigurationError, Device, DeviceClass, Environment, Panel};

/// The number of devices of one adapter.
const DEVICES: usize = 2;
/// The usual number of bytes in the largest block for the program.
const USUAL_BLOCK: usize = 0x5000;
/// The time between two examinations if the program stopped the command.
const STOP_INTERVAL: Duration = Duration::from_millis(50);

/// The options of the adapter.
const SWITCHES: &[Switch] = &[
    Switch { letter: 'n', names: &["dev"], has_value: true },
    Switch { letter: 'x', names: &["if", "tundev"], has_value: true },
    Switch { letter: 't', names: &["mtu"], has_value: true },
    Switch { letter: 's', names: &["netmask"], has_value: true },
    Switch { letter: 'd', names: &["debug"], has_value: false },
    Switch { letter: 'k', names: &["kbuff"], has_value: true },
    Switch { letter: 'i', names: &["ibuff"], has_value: true },
    Switch { letter: 'm', names: &["mac"], has_value: true },
];

/// Makes one device of an adapter.
///
/// - `arguments`: the arguments.
/// - `environment`: the properties of the machine that the devices use.
pub(super) fn create(
    arguments: &[String],
    environment: &Environment<'_>,
) -> Result<Device, ConfigurationError> {
    let open = || Network::open(&configure(arguments)?);
    let member = environment.groups.join(HOST, DEVICES, arguments, open)?;
    let panel = HostPanel(member.share());
    let link = HostLink { member, block: Vec::new() };
    Ok(Device { unit: Box::new(AdapterUnit::new(link, true, environment)), panel: Box::new(panel) })
}

/// Reads an IPv4 address.
///
/// - `argument`: the argument.
fn address(argument: Argument<'_>) -> Result<Ipv4Addr, ConfigurationError> {
    argument.text.parse().map_err(|_| argument.error("this is not an IPv4 address"))
}

/// Reads a network mask, and returns the prefix length.
///
/// - `argument`: the argument.
fn prefix(argument: Argument<'_>) -> Result<u8, ConfigurationError> {
    let mask = address(argument)?.to_bits();
    if mask.leading_ones() + mask.trailing_zeros() != 32 && mask != u32::MAX {
        return Err(argument.error("this is not a network mask"));
    }
    Ok(mask.leading_ones() as u8)
}

/// Reads the largest number of bytes in a packet.
///
/// - `argument`: the argument.
fn mtu(argument: Argument<'_>) -> Result<u16, ConfigurationError> {
    let limit = LONGEST_BLOCK - OVERHEAD;
    let mtu = argument.number::<usize>(argument.text, |mtu| (46..=0x1_0000).contains(&mtu))?;
    Ok(mtu.min(limit) as u16)
}

/// Makes the configuration of the host adapter from the arguments.
///
/// - `arguments`: the arguments. The usual form has the options, the address of the guest, and
///   the address of the host. If the user prepared the adapter, the arguments have only its
///   name.
fn configure(arguments: &[String]) -> Result<AdapterConfig, ConfigurationError> {
    let mut config = AdapterConfig::new(Layer::Ip);
    let mut mask = 32;
    let others = if arguments.first().is_some_and(|first| first.starts_with('/')) {
        // The old form has the name of the driver, the MTU, the two addresses and the mask.
        let mut others: Vec<_> = Argument::all(arguments, 1).collect();
        if others.len() == 4 {
            mask = prefix(others.remove(3))?;
            config.mtu = mtu(others.remove(0))?;
        }
        others
    } else {
        let Options { switches, others } = Options::read(Argument::all(arguments, 0), SWITCHES)?;
        for (letter, value) in switches {
            match letter {
                'x' => config.name = Some(value.text.to_owned()),
                't' => config.mtu = mtu(value)?,
                's' => mask = prefix(value)?,
                // The other options are for the drivers that Hyperion uses.
                _ => {}
            }
        }
        others
    };
    match others[..] {
        [guest, host] => {
            config.peer = Some(address(guest)?);
            config.addresses.push((address(host)?.into(), mask));
        }
        [name] if config.name.is_none() && address(name).is_err() => {
            config.name = Some(name.text.to_owned());
            config.is_prepared = true;
        }
        [] if config.name.is_some() => config.is_prepared = true,
        [_, _, other, ..] => return Err(other.unknown()),
        _ => {
            let what = "the address of the guest and of the host, or the name of an adapter";
            return Err(ConfigurationError::Missing(what));
        }
    }
    Ok(config)
}

/// The part that the two devices share.
struct Network {
    inbox: Arc<Inbox>,
    host: HostNetwork,
    description: String,
}

impl Network {
    /// Opens the adapter of the host.
    ///
    /// - `config`: the properties of the adapter.
    fn open(config: &AdapterConfig) -> Result<Self, ConfigurationError> {
        let limit = USUAL_BLOCK.max(OVERHEAD + usize::from(config.mtu));
        let inbox = Arc::new(Inbox::new(limit));
        let on_packet = {
            let inbox = Arc::clone(&inbox);
            move |packet: &[u8]| {
                // The blocks have only packets with version 4 of the Internet Protocol.
                if packet.first().is_some_and(|first| first >> 4 == 4) {
                    inbox.add(OVERHEAD + packet.len(), |block| block::append(block, packet));
                }
            }
        };
        let name = config.name.as_deref().unwrap_or("a network adapter");
        let host = HostNetwork::open(config, on_packet).map_err(host_error(name))?;
        let description = match (config.peer, config.addresses.first()) {
            (Some(guest), Some((address, _))) => {
                format!("CTCI {guest}/{address} ({})", host.name())
            }
            _ => format!("CTCI ({})", host.name()),
        };
        Ok(Self { inbox, host, description })
    }
}

impl Drop for Network {
    /// Stops the thread that receives the packets. The thread possibly waits for space.
    fn drop(&mut self) {
        self.inbox.close();
    }
}

/// The side of one device that is not the channel.
struct HostLink {
    member: Member<Network>,
    block: Vec<u8>,
}

impl Link for HostLink {
    fn is_ready(&self) -> bool {
        true
    }

    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        self.member.host.send(packet)
    }

    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus> {
        while !self.member.inbox.take(&mut self.block, STOP_INTERVAL) {
            if data.is_stopped() {
                return Ok(UnitStatus::COMPLETE);
            }
        }
        data.put(&self.block);
        Ok(UnitStatus::COMPLETE)
    }
}

/// The side for the operator.
struct HostPanel(Shared<Network>);

impl Panel for HostPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::ChannelAdapter
    }

    fn describe(&self) -> String {
        match self.0.host.error() {
            Some(error) => format!("{} (error: {error})", self.0.description),
            None => self.0.description.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the arguments of an adapter.
    ///
    /// - `line`: the arguments.
    fn read(line: &str) -> Result<AdapterConfig, ConfigurationError> {
        configure(&line.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn the_arguments_have_many_forms() {
        let guest = Ipv4Addr::new(10, 1, 1, 2);
        let host = Ipv4Addr::new(10, 1, 1, 1);
        for (line, name, mtu, prefix) in [
            ("10.1.1.2 10.1.1.1", None, 1500, 32),
            ("-n /dev/net/tun -t 9000 -s 255.255.255.0 10.1.1.2 10.1.1.1", None, 9000, 24),
            ("--if=tun5 -d 10.1.1.2 10.1.1.1", Some("tun5"), 1500, 32),
            ("/dev/net/tun 1492 10.1.1.2 10.1.1.1 255.255.255.252", None, 1492, 30),
        ] {
            let config = read(line).unwrap();
            assert_eq!((config.peer, config.is_prepared), (Some(guest), false), "{line}");
            assert_eq!(config.addresses, [(host.into(), prefix)], "{line}");
            assert_eq!((config.name.as_deref(), config.mtu), (name, mtu), "{line}");
        }
        for line in ["tun7", "-x tun7"] {
            let config = read(line).unwrap();
            assert_eq!((config.name.as_deref(), config.is_prepared), (Some("tun7"), true));
        }
        for line in [
            "10.1.1.2",
            "10.1.1.2 host",
            "10.1.1.2 10.1.1.1 10.1.1.3",
            "-t 10 10.1.1.2 10.1.1.1",
            "-s 255.0.255.0 10.1.1.2 10.1.1.1",
            "-z 10.1.1.2 10.1.1.1",
            "-t 1500",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
