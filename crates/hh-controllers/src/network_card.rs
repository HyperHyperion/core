// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// Translated to Rust from qeth.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of an OSA network card.
//!
//! A card has three devices. The first one reads the answers of the card, the second one writes
//! messages to the card, and the third one has the data queues. The program selects the function
//! of a device with the commands that it uses. Thus all devices have the same control unit.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use hh_channel::{
    ActiveQueues, ChannelPath, Command, ControlUnit, DeviceLine, OutputBuffer, QueueControl, Sense,
    Transfer, UnitStatus,
};
use hh_devices::network::ethernet::MacAddress;
use hh_devices::network::osa::{
    CardConfig, HEADER_SIZE, IncorrectHeader, Network, OpenSystemsAdapter, next_packet,
};

use crate::arguments::Argument;
use crate::device::Notice;
use crate::group::{Member, Shared};
use crate::{ConfigurationError, Device, DeviceClass, DeviceType, Environment, Panel};

/// The number of devices of a card.
const DEVICES: usize = 3;
/// The number of sense bytes.
const SENSE_LENGTH: usize = 32;
/// The longest message that the program can send.
const LONGEST_MESSAGE: usize = 0xFFFF;
/// The number of the input queues and of the output queues.
const QUEUES: (u8, u8) = (1, 4);
/// The time between two examinations if the program stopped the command.
const STOP_INTERVAL: Duration = Duration::from_millis(50);

/// The codes of the commands.
mod code {
    pub(super) const WRITE: u8 = 0x01;
    pub(super) const READ: u8 = 0x02;
    pub(super) const ESTABLISH_QUEUES: u8 = 0x1B;
    pub(super) const ACTIVATE_QUEUES: u8 = 0x1F;
    pub(super) const SET_INTERFACE: u8 = 0x81;
    pub(super) const READ_NODE: u8 = 0x82;
    pub(super) const READ_CONFIGURATION: u8 = 0xFA;
}

/// The answer to the command `SENSE ID`. After the types of the control unit and of the device,
/// it tells which commands have special functions, and the lengths of their data.
const IDENTIFIER: [u8; 28] = [
    0xFF,
    0x17,
    0x31,
    0x01,
    0x17,
    0x32,
    0x01,
    0x00, // 1731 model 1, 1732 model 1
    0x40,
    code::READ_CONFIGURATION,
    0x00,
    0x80, //
    0x41,
    code::SET_INTERFACE,
    0x00,
    0x04, //
    0x42,
    code::READ_NODE,
    0x00,
    0x40, //
    0x43,
    code::ESTABLISH_QUEUES,
    0x10,
    0x00, //
    0x44,
    code::ACTIVATE_QUEUES,
    0x00,
    0x00,
];

/// The size of the description of a node.
const NODE: usize = 32;
/// The descriptions in the configuration data: the device, the control unit, and the network
/// card.
const ELEMENTS: [&[u8; NODE]; 3] = [
    &node(*b"\xD0\x01\x06\x00", *b"1732", b'1', b'1'),
    &node(*b"\xD0\x02\x00\x00", *b"1730", b'1', b'2'),
    &node(*b"\xF0\x00\x06\x00", *b"1730", b'2', b'3'),
];

/// Makes the description of a node. The texts are EBCDIC.
///
/// - `start`: the first bytes, with the type.
/// - `kind`: the number of the machine type.
/// - `model`: the last digit of the model.
/// - `serial`: the last digit of the serial number.
const fn node(start: [u8; 4], kind: [u8; 4], model: u8, serial: u8) -> [u8; NODE] {
    /// Changes an ASCII digit into EBCDIC.
    ///
    /// - `digit`: the digit.
    const fn digit(digit: u8) -> u8 {
        digit | 0xF0
    }
    let mut node = [0; NODE];
    let mut at = 0;
    while at < 30 {
        node[at] = match at {
            0..4 => start[at],
            6..10 => digit(kind[at - 6]),
            12 => digit(model),
            // The manufacturer is `HRC`, and the place is `ZZ`.
            13 => 0xC8,
            14 => 0xD9,
            15 => 0xC3,
            16 | 17 => 0xE9,
            29 => digit(serial),
            _ => digit(0),
        };
        at += 1;
    }
    node
}

/// The network cards.
pub(crate) struct NetworkCardType;

impl DeviceType for NetworkCardType {
    fn names(&self) -> &'static [&'static str] {
        &["OSA", "QETH", "OSD"]
    }

    fn create(
        &self,
        _: &'static str,
        arguments: &[String],
        line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let (mut config, path) = configure(arguments)?;
        config.device = environment.location.number;
        let make = || {
            let queues = Arc::new(QueueControl::new(QUEUES.0, QUEUES.1));
            let control = Arc::clone(&queues);
            let adapter = OpenSystemsAdapter::new(config, move || control.call());
            Ok(Card { adapter, queues })
        };
        let card = environment.groups.join("OSA", DEVICES, arguments, make)?;
        let control = Arc::clone(&card.queues);
        line.on_reset(move || control.call());
        let panel = CardPanel { card: card.share() };
        let unit = CardUnit {
            card,
            sense: Sense::new(SENSE_LENGTH),
            device: environment.location.number,
            path,
            interface: 0,
            is_identified: false,
            tell: environment.tell.clone(),
        };
        Ok(Device { unit: Box::new(unit), panel: Box::new(panel) })
    }
}

/// Reads an address of the host, such as `10.1.1.1/24`.
///
/// - `argument`: the address.
/// - `longest`: the largest prefix length, which is also the usual one.
fn read_address<A: FromStr + Into<IpAddr>>(
    argument: Argument<'_>,
    longest: u8,
) -> Result<(IpAddr, u8), ConfigurationError> {
    let (address, prefix) = match argument.text.split_once('/') {
        Some((address, prefix)) => (address, argument.number(prefix, |prefix| prefix <= longest)?),
        None => (argument.text, longest),
    };
    let address = address.parse::<A>();
    let address = address.map_err(|_| argument.error("this is not an IP address of this type"))?;
    Ok((address.into(), prefix))
}

/// Makes the configuration of the card. The second value is the identifier of the channel path.
///
/// - `arguments`: the arguments. Each option is a word, and its value is the next argument.
fn configure(arguments: &[String]) -> Result<(CardConfig, Option<u8>), ConfigurationError> {
    /// The shortest maximum length of a packet.
    const SHORTEST_PACKET: u16 = 60;
    let mut config = CardConfig::default();
    let (mut path, mut mask) = (None, None);
    let (mut ipv4, mut ipv6) = (None, None);
    let mut arguments = Argument::all(arguments, 0);
    while let Some(option) = arguments.next() {
        let name = option.text.to_ascii_lowercase();
        let mut value = || arguments.next().ok_or_else(|| option.error("its value is missing"));
        match name.as_str() {
            "ifname" => config.name = Some(value()?.text.to_owned()),
            "hwaddr" => {
                let value = value()?;
                let mac = value.text.parse().ok().filter(|mac: &MacAddress| mac.is_private());
                let error = || value.error("this is not a private Ethernet address");
                config.mac = Some(mac.ok_or_else(error)?);
            }
            "ipaddr" => ipv4 = Some(read_address::<Ipv4Addr>(value()?, 32)?),
            "ipaddr6" => ipv6 = Some(read_address::<Ipv6Addr>(value()?, 128)?),
            "netmask" => {
                let value = value()?;
                let bits = value.text.parse::<Ipv4Addr>().map(Ipv4Addr::to_bits).ok();
                let bits = bits.filter(|bits| bits.leading_ones() + bits.trailing_zeros() >= 32);
                let bits = bits.ok_or_else(|| value.error("this is not a network mask"))?;
                mask = Some(bits.leading_ones() as u8);
            }
            "mtu" => {
                let value = value()?;
                config.mtu = Some(value.number(value.text, |mtu| mtu >= SHORTEST_PACKET)?);
            }
            "chpid" => {
                let value = value()?;
                let number = u8::from_str_radix(value.text, 16);
                path = Some(number.map_err(|_| value.error("this is not a number of a path"))?);
            }
            // This option is for the drivers that Hyperion uses.
            "iface" => {
                value()?;
            }
            "debug" | "debugpacket" | "debugdata" | "debugupdown" | "nodebug" => {}
            _ => return Err(option.unknown()),
        }
    }
    let ipv4 = ipv4.map(|(address, prefix)| (address, mask.unwrap_or(prefix)));
    config.addresses = ipv4.into_iter().chain(ipv6).collect();
    Ok((config, path))
}

/// The parts that the devices of a card share.
struct Card {
    adapter: OpenSystemsAdapter,
    queues: Arc<QueueControl>,
}

/// The control unit of one device.
struct CardUnit {
    card: Member<Card>,
    sense: Sense,
    device: u16,
    /// The identifier of the channel path, if the configuration has it.
    path: Option<u8>,
    /// The interface that the program selected for the command to read its description.
    interface: u32,
    /// The program identified itself on this device. Thus it can read answers.
    is_identified: bool,
    tell: Notice,
}

impl CardUnit {
    /// Returns the identifier of the channel path.
    fn path(&self) -> u8 {
        self.path.unwrap_or((self.device >> 8) as u8)
    }

    /// Returns the numbers that identify the control unit: the channel path, and the last byte of
    /// the first device number.
    fn place(&self) -> [u8; 2] {
        [self.path(), self.card.adapter.first_device() as u8]
    }

    /// Writes a message to the card.
    ///
    /// - `data`: the data of the command.
    fn write(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        match self.card.adapter.write(&data.take_all(LONGEST_MESSAGE)) {
            Ok(true) => self.is_identified = true,
            Ok(false) => {}
            // The card does not answer. The program finds this with a time limit.
            Err(problem) => (self.tell)(problem.to_string()),
        }
        UnitStatus::COMPLETE
    }

    /// Waits for an answer of the card.
    ///
    /// - `data`: the data of the command.
    fn read(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        if !self.is_identified {
            return self.sense.fail(0) | UnitStatus::MODIFIER;
        }
        while !data.is_stopped() {
            if let Some(answer) = self.card.adapter.read(STOP_INTERVAL) {
                data.put(&answer);
                return UnitStatus::COMPLETE;
            }
        }
        self.is_identified = false;
        UnitStatus::COMPLETE
    }

    /// Selects the interface that the next command describes.
    ///
    /// - `data`: the data of the command.
    fn set_interface(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        /// The bits that select the description. They cannot all be one.
        const SELECTOR: u32 = 0x0003_0000;
        let mut interface = [0; 4];
        let length = data.take(&mut interface);
        let interface = u32::from_be_bytes(interface);
        let is_correct = interface & !SELECTOR == 0xB000_0000 && interface & SELECTOR != SELECTOR;
        if length < 4 || !is_correct {
            return self.sense.fail(Sense::COMMAND_REJECT);
        }
        self.interface = interface & SELECTOR;
        UnitStatus::COMPLETE
    }

    /// Describes the interface that the command before this one selected.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn read_node(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.previous != Some(code::SET_INTERFACE) {
            return self.sense.fail(Sense::COMMAND_REJECT);
        }
        // The first part describes the control unit, and the second one the interface.
        let mut nodes = [*ELEMENTS[1], [0; NODE]];
        nodes[0][..4].copy_from_slice(&[0, 0, 6, 0xFF]);
        nodes[0][30] = self.path();
        nodes[1][0] = 0x20;
        nodes[1][2..4].copy_from_slice(&self.place());
        data.put(&nodes[0]);
        if self.interface == 0 {
            data.put(&nodes[1]);
        }
        UnitStatus::COMPLETE
    }

    /// Returns the configuration data: three descriptions, and the place of the control unit.
    ///
    /// - `data`: the data of the command.
    fn read_configuration(&self, data: &mut Transfer<'_>) -> UnitStatus {
        for (index, element) in ELEMENTS.into_iter().enumerate() {
            let mut element = *element;
            element[30] = self.path();
            if index == 0 {
                element[31] = self.device as u8;
            }
            data.put(&element);
        }
        let mut qualifier = [0; NODE];
        qualifier[0] = 0x80;
        qualifier[2..4].copy_from_slice(&self.place());
        data.put(&qualifier);
        UnitStatus::COMPLETE
    }

    /// Moves the packets until the program stops the device.
    ///
    /// - `data`: the data of the command.
    fn exchange(&mut self, data: &mut Transfer<'_>) -> UnitStatus {
        let Some(mut queues) = data.activate_queues(&self.card.queues) else {
            return self.sense.fail(Sense::COMMAND_REJECT);
        };
        let mut exchange = QueueExchange::default();
        while queues.wait(exchange.wait_limit()) {
            if let Some(network) = self.card.adapter.network() {
                exchange.send(&mut queues, &network);
                exchange.receive(&mut queues, &network);
            }
        }
        UnitStatus::COMPLETE
    }
}

/// Moves packets between the data queues and the network.
#[derive(Default)]
struct QueueExchange {
    /// A packet of the program.
    packet: Vec<u8>,
    /// Packets from the network.
    received: Vec<u8>,
    /// The position of the first packet that the program did not get.
    start: usize,
    /// The number of waits because the program had no empty buffer.
    waits: u32,
}

impl QueueExchange {
    /// Returns the longest time to wait for a call. Some programs do not call the device after
    /// they filled a buffer, and no program calls it after it emptied a buffer.
    fn wait_limit(&self) -> Duration {
        const USUAL: Duration = Duration::from_millis(50);
        const FULL: Duration = Duration::from_millis(1);
        if self.start < self.received.len() { FULL } else { USUAL }
    }

    /// Sends the packets of the program.
    ///
    /// - `queues`: the data queues.
    /// - `network`: the network.
    fn send(&mut self, queues: &mut ActiveQueues<'_>, network: &Network) {
        while let Some(mut buffer) = queues.next_output() {
            let is_correct = self.send_buffer(&mut buffer, network);
            queues.finish_output(&buffer, is_correct);
        }
    }

    /// Sends the packets of one buffer. It returns false if the buffer has an error.
    ///
    /// - `buffer`: the buffer.
    /// - `network`: the network.
    fn send_buffer(&mut self, buffer: &mut OutputBuffer<'_>, network: &Network) -> bool {
        loop {
            let mut header = [0; HEADER_SIZE];
            if buffer.take(&mut header).is_err() {
                return false;
            }
            match network.length(&header) {
                Ok(length) => self.packet.resize(length, 0),
                Err(IncorrectHeader) => return false,
            }
            if buffer.take(&mut self.packet).is_err() {
                return false;
            }
            network.send(&header, &self.packet);
            if !buffer.next_element() {
                return true;
            }
        }
    }

    /// Gives the packets from the network to the program. If the program has no empty buffer, the
    /// packets wait.
    ///
    /// - `queues`: the data queues.
    /// - `network`: the network.
    fn receive(&mut self, queues: &mut ActiveQueues<'_>, network: &Network) {
        /// The number of waits before the program gets one more interruption.
        const PATIENCE: u32 = 100;
        loop {
            if self.start == self.received.len() {
                (self.start, self.waits) = (0, 0);
                if !network.take(&mut self.received) {
                    return;
                }
            }
            let Some(mut buffer) = queues.next_input() else {
                self.waits += 1;
                if self.waits.is_multiple_of(PATIENCE) {
                    queues.interrupt();
                }
                return;
            };
            while let Some((packet, rest)) = next_packet(&self.received[self.start..]) {
                match buffer.add(&[packet]) {
                    Ok(true) => {}
                    // This packet goes into the next buffer.
                    Ok(false) if buffer.has_data() => break,
                    // No buffer is sufficiently large for the packet. Thus it is lost.
                    Ok(false) => {}
                    Err(_) => {
                        queues.reject_input();
                        return;
                    }
                }
                self.start = self.received.len() - rest.len();
            }
            queues.finish_input(buffer);
        }
    }
}

impl ControlUnit for CardUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        matches!(code, hh_channel::code::NO_OPERATION | code::ACTIVATE_QUEUES)
    }

    fn identifier(&self) -> &[u8] {
        &IDENTIFIER
    }

    fn channel_path(&self) -> ChannelPath {
        /// The place of the channel on the link, as Hyperion reports it.
        const LINK: u8 = 0x0D;
        let [_, unit] = self.place();
        ChannelPath {
            kind: ChannelPath::NETWORK,
            identifier: self.path,
            link_address: u16::from_be_bytes([LINK, unit]),
        }
    }

    fn queues(&self) -> Option<Arc<QueueControl>> {
        Some(Arc::clone(&self.card.queues))
    }

    fn reset(&mut self) {
        self.sense.clear();
        self.is_identified = false;
        self.card.adapter.reset();
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.code == code::READ_CONFIGURATION {
            return self.read_configuration(data);
        }
        if !self.card.is_complete() {
            return self.sense.fail(Sense::INTERVENTION_REQUIRED);
        }
        match command.code {
            code::WRITE => self.write(data),
            code::READ => self.read(data),
            code::SET_INTERFACE => self.set_interface(data),
            code::READ_NODE => self.read_node(command, data),
            code::ESTABLISH_QUEUES => match data.establish_queues(&self.card.queues) {
                Ok(()) => UnitStatus::COMPLETE,
                Err(_) => self.sense.fail(Sense::COMMAND_REJECT),
            },
            code::ACTIVATE_QUEUES => self.exchange(data),
            _ => self.sense.fail(Sense::COMMAND_REJECT),
        }
    }
}

/// The side for the operator.
struct CardPanel {
    card: Shared<Card>,
}

impl Panel for CardPanel {
    fn class(&self) -> DeviceClass {
        DeviceClass::NetworkCard
    }

    fn describe(&self) -> String {
        format!("OSA {}", self.card.adapter.describe())
    }
}

#[cfg(test)]
mod tests;
