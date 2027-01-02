// SPDX-License-Identifier: QPL-1.0

//! The commands for the devices.

use std::str::FromStr;

use hh_controllers::DeviceClass;

use super::{CommandEntry, Context, Function, Reply, usage};
use crate::DeviceAddress;
use crate::config::{DeviceConfig, DeviceNumbers};

/// The commands of this module.
pub(super) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        names: &["attach"],
        usage: "device type [arguments]",
        summary: "Adds one or more devices.",
        function: Function::Direct(|context, arguments| {
            let [numbers, device_type, arguments @ ..] = arguments else {
                return Err(usage("attach"));
            };
            context.emulator.attach_all(&DeviceConfig {
                numbers: numbers.parse()?,
                device_type: (*device_type).to_owned(),
                arguments: owned(arguments),
            })
        }),
    },
    CommandEntry {
        names: &["detach"],
        usage: "device",
        summary: "Removes one or more devices.",
        function: Function::Direct(|context, arguments| {
            let [numbers] = arguments else { return Err(usage("detach")) };
            for address in addresses(numbers)? {
                context.emulator.detach(address)?;
            }
            Ok(Vec::new())
        }),
    },
    CommandEntry {
        names: &["devinit"],
        usage: "device [arguments]",
        summary: "Puts a different file into a device, or opens the same file again.",
        function: Function::Direct(|context, arguments| {
            let Some((device, arguments)) = arguments.split_first() else {
                return Err(usage("devinit"));
            };
            let address: DeviceAddress = device.parse()?;
            let new = (!arguments.is_empty()).then(|| owned(arguments));
            context.emulator.reinitialize(address, new)?;
            Ok(vec![format!("device {address} is ready")])
        }),
    },
    CommandEntry {
        names: &["devlist"],
        usage: "[device | class]",
        summary: "Shows the devices.",
        function: Function::Direct(list),
    },
    CommandEntry {
        names: &["i"],
        usage: "device",
        summary: "Gives the status \"attention\" of a device to the program.",
        function: Function::Direct(|context, arguments| {
            let [device] = arguments else { return Err(usage("i")) };
            context.emulator.shared().devices.request_attention(device.parse()?)?;
            Ok(Vec::new())
        }),
    },
];

/// Copies arguments.
///
/// - `arguments`: the arguments.
fn owned(arguments: &[&str]) -> Vec<String> {
    arguments.iter().map(|&argument| argument.to_owned()).collect()
}

/// Returns each device in a list of numbers.
///
/// - `text`: the list, such as `0200-0207`.
fn addresses(text: &str) -> Result<Vec<DeviceAddress>, String> {
    let numbers = DeviceNumbers::from_str(text)?;
    let set = numbers.channel_set;
    Ok(numbers.iter().map(|number| DeviceAddress { set, number }).collect())
}

/// Shows the devices.
///
/// - `context`: the state of the command.
/// - `arguments`: the numbers or the class, if the list must not show all devices.
fn list(context: &Context, arguments: &[&str]) -> Reply {
    let mut devices = context.emulator.devices();
    if let Some(filter) = arguments.first() {
        let is_class = |class: DeviceClass| class.to_string().eq_ignore_ascii_case(filter);
        if CLASSES.into_iter().any(is_class) {
            devices.retain(|device| is_class(device.class));
        } else {
            let addresses = addresses(filter)?;
            devices.retain(|device| addresses.contains(&device.address));
        }
    }
    if devices.is_empty() {
        return Err("there is no such device".into());
    }
    let lines = devices.iter().map(|device| {
        let state = if device.is_enabled { "" } else { " (not enabled)" };
        let (class, kind) = (device.class.to_string(), &device.device_type);
        let prefix = device.prefix.as_ref().map(|prefix| format!(" [prefix {prefix}]"));
        let (description, prefix) = (&device.description, prefix.unwrap_or_default());
        format!("{} {class:<4} {kind:<6} {description}{prefix}{state}", device.address)
    });
    Ok(lines.collect())
}

/// All classes of devices.
const CLASSES: [DeviceClass; 10] = [
    DeviceClass::CardReader,
    DeviceClass::CardPunch,
    DeviceClass::Printer,
    DeviceClass::Console,
    DeviceClass::Display,
    DeviceClass::Disk,
    DeviceClass::Tape,
    DeviceClass::ChannelAdapter,
    DeviceClass::CommunicationLine,
    DeviceClass::NetworkCard,
];
