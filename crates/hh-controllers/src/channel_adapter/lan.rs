// SPDX-License-Identifier: QPL-1.0
// CTC_LCS.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2011
//              (C) and others 2013-2022
// Translated to Rust from ctc_lcs.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The adapter LCS, which connects the program to a network with Ethernet frames.
//!
//! The program uses two devices for each connection to the network. It reads from one of them and
//! writes to the other one. A connection for Systems Network Architecture has only one device. An adapter can have many connections and ports. All their devices are
//! one group.

use std::io;

use hh_channel::{ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_devices::network::ethernet::MacAddress;
use hh_devices::network::station::{
    Connection, Mode, Role, Station, StationConfig, Table, WriteError,
};

use super::node::NodeLink;
use super::{AdapterUnit, Failure, LAN, Link, STOP_INTERVAL};
use crate::arguments::{Argument, Options, Switch, host_error};
use crate::group::{Member, Shared};
use crate::{ConfigurationError, Device, DeviceClass, Environment, Panel};

/// The options of the adapter.
const SWITCHES: &[Switch] = &[
    Switch { letter: 'e', names: &["mode"], has_value: true },
    Switch { letter: 'n', names: &["dev"], has_value: true },
    Switch { letter: 'x', names: &["if"], has_value: true },
    Switch { letter: 'm', names: &["mac"], has_value: true },
    Switch { letter: 'o', names: &["oat"], has_value: true },
    Switch { letter: 's', names: &["distrc"], has_value: true },
    Switch { letter: 't', names: &["maxtrc"], has_value: true },
    Switch { letter: 'd', names: &["debug"], has_value: false },
    Switch { letter: 'k', names: &["kbuff"], has_value: true },
    Switch { letter: 'i', names: &["ibuff"], has_value: true },
    Switch { letter: 'w', names: &["swrite"], has_value: false },
];

/// Makes one device of an adapter.
///
/// - `arguments`: the arguments.
/// - `line`: the line that the device uses to ask for attention.
/// - `environment`: the properties of the machine that the devices use.
pub(super) fn create(
    arguments: &[String],
    line: &DeviceLine,
    environment: &Environment<'_>,
) -> Result<Device, ConfigurationError> {
    let number = environment.location.number;
    let config = configure(arguments, number)?;
    let devices = config.table.connections.iter().map(Connection::devices).sum();
    let open = || {
        let name = config.name.as_deref().unwrap_or("a network adapter");
        Station::open(&config).map_err(host_error(name))
    };
    let member = environment.groups.join(LAN, devices, arguments, open)?;
    let connection = member.find(number).ok_or(ConfigurationError::NotInGroup(number))?;
    let panel = LanPanel { station: member.share(), connection };
    let unit: Box<dyn ControlUnit> = if member.node(connection).is_some() {
        let link = NodeLink::new(member, connection, line)?;
        Box::new(AdapterUnit::new(link, true, environment))
    } else {
        let link = LanLink { station: member, connection, block: Vec::new() };
        Box::new(AdapterUnit::new(link, true, environment))
    };
    Ok(Device { unit, panel: Box::new(panel) })
}

/// Makes the configuration of the adapter.
///
/// - `arguments`: the arguments: the options, and then the address of the program or the name of
///   an adapter that the user prepared.
/// - `device`: the number of the first device.
fn configure(arguments: &[String], device: u16) -> Result<StationConfig, ConfigurationError> {
    let Options { switches, others } = Options::read(Argument::all(arguments, 0), SWITCHES)?;
    let (mut name, mut mac, mut file, mut mode) = (None, None, None, Mode::Ip);
    for (letter, value) in switches {
        match letter {
            'x' => name = Some(value.text.to_owned()),
            'm' => {
                let read = value.text.parse().ok().filter(|mac: &MacAddress| mac.is_private());
                let error = || value.error("this is not a private Ethernet address");
                mac = Some(read.ok_or_else(error)?);
            }
            'o' => file = Some(value.text),
            'e' => {
                mode = match value.text {
                    "IP" => Mode::Ip,
                    "SNA" => Mode::Sna,
                    _ => return Err(value.error("the adapter does not have this mode")),
                }
            }
            // The other options are for the drivers that Hyperion uses.
            _ => {}
        }
    }
    let mut address = None;
    let mut is_prepared = name.is_some() && mac.is_none() && file.is_none();
    match others[..] {
        [] => {}
        [other] => match other.text.parse() {
            Ok(_) if mode == Mode::Sna => {
                return Err(other.error("this mode does not use an IP address"));
            }
            Ok(parsed) => (address, is_prepared) = (Some(parsed), false),
            Err(_) if name.is_none() && mac.is_none() && file.is_none() => {
                (name, is_prepared) = (Some(other.text.to_owned()), true);
            }
            Err(_) => return Err(other.error("this is not an IPv4 address")),
        },
        [_, other, ..] => return Err(other.unknown()),
    }
    let mut table = match file {
        Some(file) => read_table(file)?,
        None => {
            // A connection with an address gets only the frames for this address.
            let is_primary = address.is_none() && mode == Mode::Ip;
            let role = if is_primary { Role::Primary } else { Role::Usual };
            let connections = vec![Connection { device, mode, port: 0, role, address }];
            Table { connections, ..Table::default() }
        }
    };
    if file.is_none() {
        table.ports[0].mac = mac;
    }
    Ok(StationConfig { table, name, is_prepared })
}

/// Reads the file with the table of the devices.
///
/// - `name`: the name of the file.
fn read_table(name: &str) -> Result<Table, ConfigurationError> {
    let text = std::fs::read_to_string(name).map_err(host_error(name))?;
    Table::read(&text).map_err(|error| ConfigurationError::File {
        name: name.to_owned(),
        reason: error.to_string(),
    })
}

/// Makes a failure from the error of a command to write.
///
/// - `error`: the error.
pub(super) fn failure(error: WriteError) -> Failure {
    let sense = match error {
        WriteError::Block(_) => Sense::DATA_CHECK,
        WriteError::Type(_) | WriteError::Host(_) => Sense::EQUIPMENT_CHECK,
    };
    Failure::new(sense, error)
}

/// The side of one device that is not the channel.
struct LanLink {
    station: Member<Station>,
    /// The position of the connection to which the device belongs.
    connection: usize,
    block: Vec<u8>,
}

impl Link for LanLink {
    const SENSE_LENGTH: usize = 2;
    const MODEL: u8 = 0x60;

    fn write(&mut self, block: &mut [u8], data: &Transfer<'_>) -> Result<(), Failure> {
        let is_stopped = || data.is_stopped();
        self.station.write(self.connection, block, &is_stopped).map_err(failure)
    }

    fn receive(&mut self, data: &mut Transfer<'_>) -> io::Result<UnitStatus> {
        while !self.station.read(self.connection, &mut self.block, STOP_INTERVAL) {
            if data.is_stopped() {
                return Ok(UnitStatus::COMPLETE);
            }
        }
        data.put(&self.block);
        Ok(UnitStatus::COMPLETE)
    }
}

/// The side for the operator.
struct LanPanel {
    station: Shared<Station>,
    connection: usize,
}

impl Panel for LanPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::ChannelAdapter
    }

    fn describe(&self) -> String {
        format!("{LAN} {}", self.station.describe(self.connection))
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    /// Reads the arguments of an adapter.
    ///
    /// - `line`: the arguments.
    fn read(line: &str) -> Result<StationConfig, ConfigurationError> {
        configure(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>(), 0xE20)
    }

    #[test]
    fn the_arguments_have_many_forms() {
        let address = Some(Ipv4Addr::new(10, 1, 1, 2));
        for (line, name, is_prepared, address) in [
            ("", None, false, None),
            ("10.1.1.2", None, false, address),
            ("-e IP -n /dev/net/tun -d -t 64 10.1.1.2", None, false, address),
            ("--if=tap5 10.1.1.2", Some("tap5"), false, address),
            ("tap5", Some("tap5"), true, None),
            ("-x tap5", Some("tap5"), true, None),
        ] {
            let config = read(line).unwrap();
            assert_eq!((config.name.as_deref(), config.is_prepared), (name, is_prepared), "{line}");
            let role = if address.is_some() { Role::Usual } else { Role::Primary };
            let connection = Connection { device: 0xE20, mode: Mode::Ip, port: 0, role, address };
            assert_eq!(config.table.connections, [connection], "{line}");
        }
        let config = read("-x tap5 -m 02:00:00:00:00:09").unwrap();
        let mac = Some(MacAddress([2, 0, 0, 0, 0, 9]));
        assert_eq!((config.is_prepared, config.table.ports[0].mac), (false, mac));
        for (line, name) in [("-e SNA", None), ("-e SNA tap5", Some("tap5"))] {
            let config = read(line).unwrap();
            assert_eq!((config.name.as_deref(), config.is_prepared), (name, name.is_some()));
            let role = Role::Usual;
            let connection =
                Connection { device: 0xE20, mode: Mode::Sna, port: 0, role, address: None };
            assert_eq!(config.table.connections, [connection]);
        }
        for line in [
            "-m 00:00:00:00:00:09",
            "-e SNA 10.1.1.2",
            "-e TR",
            "10.1.1.2 10.1.1.1",
            "-x tap5 tap6",
            "-m 02:00:00:00:00:09 tap6",
            "-o hh-no-such-file",
            "-z",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }

    #[test]
    fn a_file_can_have_many_connections() {
        let path = std::env::temp_dir().join(format!("hh-controllers-oat-{}", std::process::id()));
        let arguments = ["-o".to_owned(), path.to_str().unwrap().to_owned()];
        let read = |text| {
            std::fs::write(&path, text).unwrap();
            configure(&arguments, 0xE20)
        };
        let config = read("0E40 IP 0 PRI\n0E43 IP 1 NO 10.1.1.2\n");
        let error = read("0E40 IP 9");
        std::fs::remove_file(&path).unwrap();
        let config = config.unwrap();
        assert!(config.table.connections.len() == 2 && !config.is_prepared);
        assert!(error.unwrap_err().to_string().contains("line 1"));
    }
}
