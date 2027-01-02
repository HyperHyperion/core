// SPDX-License-Identifier: QPL-1.0

use std::cell::{Cell, RefCell};
use std::net::Ipv6Addr;

use super::message::{Builder, Function, Header, Kind, Message, field, half, word};
use super::*;

/// A card without a network.
struct TestCard {
    addresses: RefCell<Addresses>,
    layer: Cell<Option<Layer>>,
    is_started: Cell<bool>,
    /// The result for the next address, if it is not the usual one.
    has_host_error: Cell<bool>,
}

impl TestCard {
    /// Makes a card that the program did not use.
    fn new() -> Self {
        Self {
            addresses: RefCell::default(),
            layer: Cell::new(None),
            is_started: Cell::new(false),
            has_host_error: Cell::new(false),
        }
    }
}

impl Card for TestCard {
    fn open(&self, layer: Layer) -> io::Result<u16> {
        self.layer.set(Some(layer));
        Ok(0x0123)
    }

    fn start(&self, is_started: bool) {
        self.is_started.set(is_started);
    }

    fn mac(&self) -> MacAddress {
        MacAddress([0x40, 1, 2, 3, 4, 5])
    }

    fn add(&self, address: Address) -> Result<(), Refusal> {
        if self.has_host_error.get() {
            return Err(Refusal::Host);
        }
        self.addresses.borrow_mut().add(address)
    }

    fn remove(&self, address: Address) -> bool {
        self.addresses.borrow_mut().remove(address)
    }

    fn accept_all(&self, is_wanted: bool) {
        self.addresses.borrow_mut().accepts_all = is_wanted;
    }
}

/// The program, which sends messages to the card.
struct Program {
    protocol: Protocol,
    card: TestCard,
}

impl Program {
    /// Makes a program that did not send a message.
    fn new() -> Self {
        Self { protocol: Protocol::default(), card: TestCard::new() }
    }

    /// Sends a unit, and returns the answer.
    ///
    /// - `kind`: the type of the message.
    /// - `builder`: the unit.
    fn send(&mut self, kind: Kind, builder: Builder) -> Result<Answer, Problem> {
        let header = Header { sequence: 0x77, ..Header::default() };
        self.protocol.answer(&builder.finish(kind, 1, &header), &self.card)
    }

    /// Sends a unit, and returns the message that answers it.
    ///
    /// - `kind`: the type of the message.
    /// - `builder`: the unit.
    fn ask(&mut self, kind: Kind, builder: Builder) -> Vec<u8> {
        match self.send(kind, builder) {
            Ok(Answer::Message(answer)) => answer,
            other => panic!("the card does not answer: {other:?}"),
        }
    }

    /// Sends a command for the network, and returns the contents of the answer.
    ///
    /// - `code`: the code of the command.
    /// - `version`: the version of the Internet Protocol, or zero.
    /// - `data`: the data of the command.
    fn command(&mut self, code: u8, version: u8, data: &[u8]) -> Vec<u8> {
        let mut contents = vec![0; 20];
        (contents[0], contents[1], contents[11]) = (code, 0x81, version);
        contents.extend_from_slice(data);
        let usual = Builder::new(Function::Enable).finish(Kind::Network, 9, &Header::default());
        let message = Message::new(&usual).unwrap().answer(9, [0; 4], &contents);
        let answer = match self.protocol.answer(&message, &self.card) {
            Ok(Answer::Message(answer)) => answer,
            other => panic!("the card does not answer: {other:?}"),
        };
        assert_eq!((word(&answer, 4), word(&answer, 12)), (Some(0), Some(answer.len() as u32)));
        let answer = Message::new(&answer).unwrap();
        assert_eq!((answer.contents[0], answer.contents[1]), (code, 0));
        answer.contents.to_vec()
    }

    /// Sends a command for the network, and returns the return code.
    ///
    /// - `code`: the code of the command.
    /// - `version`: the version of the Internet Protocol, or zero.
    /// - `data`: the data of the command.
    fn code(&mut self, code: u8, version: u8, data: &[u8]) -> u16 {
        half(&self.command(code, version, data), 4).unwrap()
    }
}

/// Makes the unit that selects the layer of the network.
///
/// - `protocol`: the number of the protocol.
fn enable_stream(protocol: u8) -> Builder {
    let network = [&[0, 0, 0, 0, 0, 0, 0, 8][..], b"PORTNAME"].concat();
    Builder::new(Function::Enable).protocol(protocol, *b"FILT").field(field::NETWORK, &network)
}

#[test]
fn the_program_opens_the_connections() {
    let mut program = Program::new();
    let mut identification = vec![0, 0, 0x80, 0, 0, 0, 0, 1, 0x15, 1, 1, 0x80];
    identification.extend(b"HOST\0\0\0\0\0\0PORTNAME1234");
    let answer = program.protocol.answer(&identification, &program.card).unwrap();
    assert!(matches!(answer, Answer::Identification(answer) if answer.len() == 34));

    let unit = Builder::new(Function::Enable)
        .protocol(0x7E, *b"FILT")
        .field(field::TIME, &[1; 8])
        .field(0x0C, &[0; 9]);
    let answer = program.ask(Kind::Connection, unit);
    // This is the complete answer, as Hyperion makes it.
    let expected = [
        &[0x00, 0xE0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0x14, 0, 0, 0, 0x5B, 0x0F, 0xFC, 0, 1][..],
        &[0, 0, 0, 0, 0x81, 0x7E, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1C, 0, 0x23, 0, 0, 0x23, 5],
        b"HOST",
        &[1, 0, 0, 0x23, 0, 0, 0, 0x38],
        &[0, 0x0C, 0x41, 2, 0, 0x17, 0, 0, 0, 0, 0, 0],
        &[0, 0x0B, 4, 1, 0x7E, 4, 5, 0xD8, 0xC5, 0xE3, 0xF2],
        &[0, 0x0C, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0],
    ];
    assert_eq!(answer, expected.concat());

    let setup = |token| {
        Builder::new(Function::Setup)
            .token(field::CONNECTION, token)
            .field(field::REQUESTED, &[0xC8, 0])
            .field(field::DEVICE, &[0x0E, 0x22, 0, 0x22])
    };
    let answer = program.ask(Kind::Connection, setup(*b"CONN"));
    assert_eq!(answer[59], Function::Confirm as u8);
    assert_eq!(answer[68..77], *b"\0\x09\x04\x04\x05CONN");
    assert_eq!(answer[86..94], [0, 8, 4, 7, 0x40, 0, 0, 0]);

    for (protocol, layer) in [(8, Layer::Ethernet), (3, Layer::Ip)] {
        let answer = program.ask(Kind::Stream, enable_stream(protocol));
        assert_eq!(program.card.layer.get(), Some(layer));
        assert_eq!((answer[24], answer[25], answer[72]), (0x41, 2, protocol));
        // The card acknowledges the number of the message.
        assert_eq!(answer[32..36], [0, 0, 0, 0x77]);
        assert_eq!(answer[44..48], *b"CONN");
        let network = &answer[79..];
        assert_eq!(network[..10], [0, 24, 4, 0x0A, 0, 0, 0, 0, 1, 0x23]);
        assert_eq!((&network[12..20], network[20], network.len()), (&b"PORTNAME"[..], 1, 24));
    }
    let answer = program.ask(Kind::Stream, setup(*b"DATA"));
    assert_eq!(answer[86..94], [0, 8, 4, 7, 0xC8, 0, 0, 0]);
    assert_eq!(answer[94..], [0, 8, 4, 0x0B, 0x0E, 0x22, 0, 0x22]);
    let answer = program.ask(Kind::Stream, Builder::new(Function::Activate));
    assert_eq!(answer[58..60], [0x43, 0x60]);
    assert_eq!(answer[68..], *b"\0\x09\x04\x04\x05DATA");

    for kind in [Kind::Connection, Kind::Stream] {
        for function in [Function::Takedown, Function::Disable] {
            assert_eq!(program.send(kind, Builder::new(function)).unwrap(), Answer::Nothing);
        }
    }
}

#[test]
fn incorrect_messages_have_no_answer() {
    let mut program = Program::new();
    let enable = || Builder::new(Function::Enable);
    let correct = enable_stream(3).finish(Kind::Stream, 1, &Header::default());
    for length in (0..correct.len()).filter(|&length| length != 4) {
        let result = program.protocol.answer(&correct[..length], &program.card);
        assert!(matches!(result, Err(Problem::TooShort)), "{length}: {result:?}");
    }
    let result = program.send(Kind::Connection, enable());
    assert!(matches!(result, Err(Problem::NoField(field::PROTOCOL))));
    let result = program.send(Kind::Connection, Builder::new(Function::Activate));
    assert!(matches!(result, Err(Problem::Function(0x60))));
    let mut other = correct;
    other[24] = 0x99;
    let result = program.protocol.answer(&other, &program.card);
    assert!(matches!(result, Err(Problem::Message(0x99))));
    let end = [0, 0, 0xC0, 0, 0x80, 0, 0, 0];
    assert_eq!(program.protocol.answer(&end, &program.card).unwrap(), Answer::Nothing);
    let result = program.protocol.answer(&[1, 2, 3, 4], &program.card);
    assert!(matches!(result, Err(Problem::Block(0x0102_0304))));
}

#[test]
fn the_program_starts_the_network() {
    let mut program = Program::new();
    let answer = program.command(0x01, 0, &[9; 40]);
    assert_eq!(answer.len(), 16);
    assert!(program.card.is_started.get());
    // The answer has the functions of the card, and those that the program uses.
    let answer = program.command(0xB2, 4, &[9; 40]);
    assert_eq!(answer[12..], [0, 0, 0x15, 0x71, 0, 0, 4, 0]);
    let answer = program.command(0xB2, 6, &[]);
    assert_eq!(answer[12..], [0, 0, 0x14, 0x60, 0, 0, 4, 0]);

    let set = |function: u8, operation: u8| [0, 0, 0, function, 0, 8, 0, operation, 9, 9, 0, 0];
    let answer = program.command(0xB3, 4, &set(0x40, 1));
    assert_eq!((answer.len(), &answer[16..20]), (32, &[0, 0, 4, 0x40][..]));
    assert_eq!(answer[28..30], [0, 0]);
    assert_eq!(program.command(0xB3, 4, &set(0x40, 2))[16..20], [0, 0, 4, 0]);
    assert_eq!(program.code(0xB3, 4, &set(0x40, 3)), 0);
    assert_eq!(program.code(0xB3, 4, &set(0x40, 9)), 0xE00E);
    assert_eq!(program.code(0xB3, 6, &set(0x01, 1)), 1);
    assert_eq!(program.code(0xB3, 6, &[0; 4]), 6);

    assert_eq!(program.code(0x02, 0, &[]), 0);
    assert!(!program.card.is_started.get());
    assert_eq!(program.code(0xFF, 0, &[]), 1);
}

#[test]
fn the_program_registers_addresses() {
    let mut program = Program::new();
    let mac = [0, 0, 0, 6, 2, 0, 0, 0, 0, 1];
    for (add, remove, unknown) in [(0x21, 0x22, 0x2010), (0x23, 0x24, 0x200B)] {
        assert_eq!(program.code(add, 0, &mac), 0);
        assert_eq!(program.code(add, 0, &mac), 0x2005);
        assert_eq!(program.code(remove, 0, &mac), 0);
        assert_eq!(program.code(remove, 0, &mac), unknown);
        assert_eq!(program.code(add, 0, &mac[..8]), 6);
    }
    let ipv4 = [&[10, 0, 0, 2, 255, 255, 255, 0], &[0; 4][..]].concat();
    let mut ipv6 = Ipv6Addr::LOCALHOST.octets().to_vec();
    ipv6.resize(36, 0);
    for (version, data) in [(4, &ipv4), (6, &ipv6)] {
        let answer = program.command(0xB1, version, &[data, &[7; 9][..]].concat());
        assert_eq!((half(&answer, 4), &answer[20..]), (Some(0), &data[..]));
        assert_eq!(program.code(0xB1, version, data), 0xE00A);
        assert_eq!(program.code(0xB7, version, data), 0);
        assert_eq!(program.code(0xB7, version, data), 0x11);
        assert_eq!(program.code(0xB1, version, &data[..data.len() - 1]), 6);
    }
    for command in [0xB1, 0xB7] {
        assert_eq!(program.code(command, 0, &ipv4), 0x20);
    }
    let options = [&ipv4[..8], &[0, 0, 0, 3]].concat();
    assert_eq!(program.code(0xB1, 4, &options), 0xE00E);
    for last in 0..32 {
        assert_eq!(program.code(0xB1, 4, &[&[10, 1, 0, last], &ipv4[4..]].concat()), 0);
    }
    assert_eq!(program.code(0xB1, 4, &ipv4), 0xE006);
    program.card.has_host_error.set(true);
    assert_eq!(program.code(0xB1, 4, &ipv4), 0xFFFF);
}

#[test]
fn the_program_reads_the_properties_of_the_adapter() {
    let mut program = Program::new();
    let mut ask = |operation: u32, parameter: u32| {
        let mut data = vec![0xEE; 60];
        data[12..16].copy_from_slice(&operation.to_be_bytes());
        data[24..28].copy_from_slice(&parameter.to_be_bytes());
        let answer = program.command(0xB8, 0, &data);
        assert_eq!(answer[4..6], answer[36..38]);
        (half(&answer, 4).unwrap(), answer[20..].to_vec())
    };
    let (code, answer) = ask(1, 0);
    assert_eq!((code, answer.len(), half(&answer, 8)), (0, 44, Some(36)));
    assert_eq!(answer[..4], [0, 0, 0x0C, 3]);
    assert_eq!((&answer[24..29], &answer[32..36]), (&[0, 0, 0, 1, 1][..], &[0, 0, 0x0C, 3][..]));
    let (code, answer) = ask(2, 0);
    assert_eq!((code, answer.len(), half(&answer, 8)), (0, 42, Some(34)));
    assert_eq!(answer[28..], [0, 0, 0, 6, 0, 0, 0, 1, 0x40, 1, 2, 3, 4, 5]);
    assert_eq!(ask(2, 1).0, 0xE00E);
    let (code, answer) = ask(0x400, 0);
    assert_eq!((code, &answer[24..]), (0, &[1, 0, 0, 3, 0, 0, 0, 5, 0xEE, 0xEE, 0xEE, 0xEE][..]));
    assert_eq!(ask(0x800, 1).0, 0);
    assert_eq!(ask(0x1_0000, 0).1.len(), 60);
    assert_eq!(ask(4, 0).0, 0xE00E);
    assert!(program.card.addresses.borrow().accepts_all);
    assert_eq!(program.command(0xC3, 6, &[0; 30])[20..], [0x42, 1, 2, 3, 4, 5, 0xFF, 0xFE]);
    assert_eq!(program.command(0xB6, 4, &[5; 9])[20..], [0]);
}

/// Makes the part of a network that gets the data of the host.
///
/// - `layer`: the type of data.
/// - `limit`: the size of the area for the packets.
/// - `addresses`: the addresses of the program.
fn exchange(layer: Layer, limit: usize, addresses: &[Address]) -> Exchange {
    let mut known = Addresses::default();
    addresses.iter().for_each(|address| known.add(*address).unwrap());
    Exchange {
        layer,
        networks: Vec::new(),
        addresses: RwLock::new(known),
        inbox: Inbox::new(limit),
        is_started: AtomicBool::new(true),
        counters: Arc::default(),
    }
}

#[test]
fn the_program_gets_only_its_packets() {
    let own = Address::Ethernet(MacAddress([2, 0, 0, 0, 0, 1]));
    let exchange = exchange(Layer::Ethernet, 120, &[own]);
    let frame = |last, length| [&[2, 0, 0, 0, 0, last], &vec![last; length][..]].concat();
    assert!(exchange.deliver(&frame(1, 14), false));
    assert!(!exchange.deliver(&frame(2, 14), false));
    assert!(!exchange.deliver(&[2, 0, 0, 0, 0, 1], false));
    assert!(exchange.deliver(&frame(1, 20), false));
    // The area is full.
    assert!(!exchange.deliver(&frame(1, 20), false));
    assert_eq!(exchange.counters.lost.load(Ordering::Relaxed), 1);
    let mut packets = Vec::new();
    assert!(exchange.inbox.take(&mut packets, Duration::ZERO));
    let (first, rest) = next_packet(&packets).unwrap();
    assert_eq!((first[0], first[3], &first[HEADER..]), (2, 3, &frame(1, 14)[..]));
    let (second, rest) = next_packet(rest).unwrap();
    assert_eq!((second.len(), next_packet(rest)), (HEADER + 26, None));

    exchange.is_started.store(false, Ordering::Relaxed);
    assert!(!exchange.deliver(&frame(1, 14), false));
}

#[test]
fn a_network_for_packets_uses_ip_addresses() {
    let exchange = exchange(Layer::Ip, 500, &[Address::Ip([10, 0, 0, 2].into())]);
    let mut packet = [0; 20];
    (packet[0], packet[16], packet[19]) = (0x45, 10, 2);
    assert!(exchange.deliver(&packet, false));
    packet[19] = 3;
    assert!(!exchange.deliver(&packet, false) && !exchange.deliver(&[], false));
}

#[test]
fn the_configuration_selects_the_adapter() {
    let name = Some("tap5".to_owned());
    let config = CardConfig { name, device: 0xE20, ..CardConfig::default() };
    assert!(config.host(Layer::Ethernet).is_prepared);
    assert_eq!(config.private_mac(1), MacAddress([2, 0, 0, 1, 0x0E, 0x20]));
    let config = CardConfig { mtu: Some(900), ..config };
    let host = config.host(Layer::Ip);
    assert_eq!((host.is_prepared, host.mtu, host.layer), (false, 900, Layer::Ip));
    let card = OpenSystemsAdapter::new(config, || {});
    assert!(card.network().is_none() && card.read(Duration::ZERO).is_none());
    assert_eq!(card.describe(), "not open");
}
