// SPDX-License-Identifier: QPL-1.0
// CONSOLE.C   (C) Copyright Roger Bowler and others, 1999-2016
// Translated to Rust from console.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The parts that are the same for all terminals with a connection through a network.

use std::net::Ipv4Addr;
use std::sync::Arc;

use hh_channel::{DeviceLine, Outcome, UnitStatus};
use hh_devices::terminal::{
    AddressFilter, Signal, Terminal, TerminalKind, TerminalLine, TerminalNumbers, TerminalOptions,
};

use crate::arguments::Argument;
use crate::{ConfigurationError, DeviceClass, Environment, Panel};

/// The argument in the position of a group that the terminal does not have.
const NO_GROUP: &str = "*";
/// The longest name of a group.
const LONGEST_GROUP: usize = 8;

/// Reads the arguments of a terminal: a group, the address of the client and its mask.
///
/// - `kind`: the type of the terminal.
/// - `prompts`: see [`TerminalOptions`].
/// - `arguments`: the arguments.
pub(crate) fn options<'a>(
    kind: TerminalKind,
    prompts: bool,
    mut arguments: impl Iterator<Item = Argument<'a>>,
) -> Result<TerminalOptions, ConfigurationError> {
    let mut group = String::new();
    if let Some(argument) = arguments.next().filter(|argument| argument.text != NO_GROUP) {
        let text = argument.text;
        let is_name = text.starts_with(|first: char| first.is_ascii_alphabetic())
            && text.chars().all(|character| character.is_ascii_alphanumeric())
            && text.len() <= LONGEST_GROUP;
        if !is_name {
            return Err(argument.error("a group has 1 to 8 letters and digits"));
        }
        group = text.to_ascii_uppercase();
    }
    let mut filter = AddressFilter::default();
    if let Some(argument) = arguments.next() {
        filter = AddressFilter { address: address(argument)?, mask: Ipv4Addr::BROADCAST };
    }
    if let Some(argument) = arguments.next() {
        filter.mask = address(argument)?;
        if filter.address & filter.mask != filter.address {
            return Err(argument.error("no client can have this combination of address and mask"));
        }
    }
    match arguments.next() {
        Some(argument) => Err(argument.unknown()),
        None => Ok(TerminalOptions { kind, group, filter, prompts }),
    }
}

/// Reads an address of the Internet Protocol.
///
/// - `argument`: the argument.
fn address(argument: Argument<'_>) -> Result<Ipv4Addr, ConfigurationError> {
    argument.text.parse().map_err(|_| argument.error("an example of an address is 192.168.1.0"))
}

/// Makes a terminal that the clients can find.
///
/// - `options`: the properties.
/// - `line`: the line of the device.
/// - `environment`: the properties of the machine.
pub(crate) fn connect(
    options: TerminalOptions,
    line: &DeviceLine,
    environment: &Environment<'_>,
) -> Arc<Terminal> {
    environment.terminals.add(options, Box::new(ChannelLine(line.clone())))
}

/// The connection of a terminal to its subchannel.
struct ChannelLine(DeviceLine);

impl TerminalLine for ChannelLine {
    fn numbers(&self) -> Option<TerminalNumbers> {
        let subchannel = self.0.subchannel()?;
        let id = subchannel.id();
        Some(TerminalNumbers { set: id.set, device: subchannel.device(), subchannel: id.number })
    }

    fn report(&self, signal: Signal) -> bool {
        let status = match signal {
            Signal::Ready => UnitStatus::DEVICE_END,
            Signal::Attention => UnitStatus::ATTENTION,
            Signal::Break => UnitStatus::ATTENTION | UnitStatus::UNIT_EXCEPTION,
        };
        self.0.present(status) != Outcome::Busy
    }
}

/// The side for the operator.
pub(crate) struct TerminalPanel(pub(crate) Arc<Terminal>);

impl Panel for TerminalPanel {
    fn class(&self) -> DeviceClass {
        match self.0.options().kind {
            TerminalKind::Typewriter => DeviceClass::Console,
            TerminalKind::Display | TerminalKind::Printer => DeviceClass::Display,
        }
    }

    fn describe(&self) -> String {
        let TerminalOptions { group, filter, prompts, .. } = self.0.options();
        let mut parts = Vec::new();
        if self.0.is_connected() {
            parts.push(self.0.peer().map_or("connected".to_owned(), |peer| peer.to_string()));
        } else {
            if !group.is_empty() {
                parts.push(group.clone());
            }
            if *filter != AddressFilter::default() {
                parts.push(format!("{} mask {}", filter.address, filter.mask));
            }
        }
        if !prompts {
            parts.push("noprompt".to_owned());
        }
        parts.join(" ")
    }
}
