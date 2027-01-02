// SPDX-License-Identifier: QPL-1.0

use super::*;

/// The address of the control block in these tests.
const PLACE: u32 = 0x3000;
/// The system accepts commands and requests to shut down, and it sends messages.
const MASKS: [u8; 12] = [0, 0, 0, 4, 0x80, 0x80, 0, 8, 0x40, 0x20, 0, 0];

/// Records the news for the operator.
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Recorder {
    /// Adds a line.
    fn add(&self, text: String) {
        self.0.lock().unwrap().push(text);
    }

    /// Returns all lines, and removes them.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl Operator for Recorder {
    fn message(&self, text: &str) {
        self.add(text.to_owned());
    }

    fn identified(&self, system: &SystemIdentity) {
        let SystemIdentity { kind, name, group, level } = system;
        self.add(format!("{kind}/{name}/{group}/{level:X}"));
    }

    fn changed(&self, is_active: bool) {
        self.add(format!("active: {is_active}"));
    }
}

/// A service processor with main storage.
struct Bench {
    storage: MainStorage,
    service: ServiceProcessor,
    operator: Arc<Recorder>,
}

impl Bench {
    /// Makes a service processor for a machine with two CPUs.
    fn new() -> Self {
        let service = ServiceProcessor::new(|| {});
        let operator = Arc::new(Recorder::default());
        service.set_operator(operator.clone());
        Self { storage: MainStorage::new(1 << 20).unwrap(), service, operator }
    }

    /// Does a function. The result contains the response and the full block.
    ///
    /// - `command`: the number of the function.
    /// - `length`: the length of the block.
    /// - `kind`: the type of the request.
    /// - `data`: the contents after the header.
    fn call(&self, command: u32, length: u16, kind: u8, data: &[u8]) -> (u16, Vec<u8>) {
        let place = u64::from(PLACE);
        self.storage.write(place, &vec![0; length.into()]).unwrap();
        self.storage.store(place, length).unwrap();
        self.storage.store(place + 5, kind).unwrap();
        self.storage.write(place + 8, data).unwrap();
        let outcome = self.service.call(&self.storage, PLACE, command, &facts).unwrap();
        assert_eq!(outcome, Outcome::Accepted);
        assert_eq!(self.service.take_interruption().unwrap() & ADDRESS, PLACE);
        let mut block = vec![0; length.into()];
        self.storage.read(place, &mut block).unwrap();
        (u16::from_be_bytes([block[6], block[7]]), block)
    }
}

/// Describes a machine with two CPUs.
fn facts() -> MachineFacts {
    let mut characteristics = [0; CHARACTERISTICS];
    characteristics[characteristic::Z_ARCHITECTURE.0] |= characteristic::Z_ARCHITECTURE.1;
    MachineFacts {
        storage: 1 << 37,
        expanded_storage: 3 << 20,
        cpus: 2,
        characteristics,
        speed_factors: vec![95, 90],
        ..MachineFacts::default()
    }
}

#[test]
fn the_system_gets_a_description_of_the_machine() {
    let bench = Bench::new();
    bench.service.set_load_parameter("sysg");
    assert_eq!(bench.call(0x0002_0001, 159, 0, &[]).0, 0x0300);
    let (response, block) = bench.call(0x0002_0001, 0x1000, 0, &[]);
    assert_eq!(response, 0x0010);
    let number = |place: usize, length: usize| {
        block[place..place + length].iter().fold(0, |sum, &byte| sum << 8 | u64::from(byte))
    };
    // 128 GB are 43690 increments of 3 MB.
    assert_eq!((number(8, 2), block[10], number(104, 8)), (43690, 3, 43690));
    assert_eq!(number(32, 4), 3);
    assert_eq!(&block[24..32], b"\xE2\xE8\xE2\xC7\x40\x40\x40\x40");
    let (count, first) = (number(16, 2), number(18, 2) as usize);
    assert_eq!((count, block[first], block[first + 16]), (2, 0, 1));
    assert_eq!((number(72, 2), number(number(74, 2) as usize, 2)), (1, 95));
}

#[test]
fn the_map_of_expanded_storage_has_a_limit() {
    let bench = Bench::new();
    for (increment, response) in [(0, 0x09F0), (1, 0x0010), (3, 0x0010), (4, 0x09F0)] {
        let increment = u32::to_be_bytes(increment);
        assert_eq!(bench.call(0x0025_0001, 48, 0, &increment).0, response);
    }
}

#[test]
fn incorrect_requests_have_a_response() {
    let bench = Bench::new();
    assert_eq!(bench.call(0x0099_0001, 8, 0, &[]).0, 0x01F0);
    assert_eq!(bench.call(0x0077_0005, 0x1008, 0, &[]).0, 0x0100);
    assert_eq!(bench.call(0x0077_0005, 0x1000, 0, &[]).0, 0x60F0);
    // An event of length zero, and one that is longer than the block.
    for length in [0, 0xFF] {
        assert_eq!(bench.call(0x0076_0005, 0x40, 0, &[0, length, 2]).0, 0x72F0);
    }
    assert_eq!(bench.call(0x0076_0005, 0x40, 0, &[0, 6, 0x1F]).0, 0x73F0);
    assert_eq!(bench.call(0x0078_0005, 0x40, 0, &[0, 0, 0xFF, 0xFF]).0, 0x74F0);
}

#[test]
fn a_function_can_complete_without_an_interruption() {
    let bench = Bench::new();
    let place = u64::from(PLACE);
    bench.storage.write(place, &[0, 8, 0x80, 0, 0, 0, 0, 0]).unwrap();
    let call = |command| bench.service.call(&bench.storage, PLACE, command, &facts).unwrap();
    assert_eq!(call(0x0077_0005), Outcome::Complete);
    assert!(!bench.service.has_interruption());
    assert_eq!(call(0x0002_0001), Outcome::Accepted);
    assert_eq!(call(0x0002_0001), Outcome::Busy);
    assert_eq!(call(0x0077_0005), Outcome::Complete);
    bench.service.reset();
    assert_eq!(bench.service.take_interruption(), None);
}

#[test]
fn the_system_receives_commands() {
    let bench = Bench::new();
    let send = |text: &str, is_urgent| bench.service.send_command(text, is_urgent);
    assert_eq!(send("D A,L", false), Err(SendError::NotReady("commands")));
    let (response, block) = bench.call(0x0078_0005, 0x40, 0, &MASKS);
    assert_eq!((response, &block[20..28]), (0x0020, &[0x40, 0xA0, 0, 0, 0x81, 0x80, 0, 9][..]));
    assert_eq!(bench.operator.take(), ["active: true"]);

    assert_eq!(send("", false), Err(SendError::Empty));
    assert_eq!(send(&"x".repeat(252), false), Err(SendError::TooLong));
    assert_eq!(send("D A,L", false), Ok(()));
    bench.service.request_shutdown(60).unwrap();
    assert_eq!(send("stop", true), Ok(()));
    assert!(bench.service.has_interruption());
    assert_eq!(bench.service.take_interruption(), Some(EVENT_PENDING));

    // The urgent command is first. Each event makes the block shorter.
    let (response, block) = bench.call(0x0077_0005, 0x200, 0x80, &[]);
    assert_eq!((response, block[10], block[5]), (0x0020, 9, 0));
    assert_eq!(usize::from(u16::from_be_bytes([block[0], block[1]])), 8 + 6 + 87 + 4);
    assert_eq!(&block[97..105], b"\x08\x31\x06\x30\xA2\xA3\x96\x97"[..].as_ref());
    assert_eq!(bench.call(0x0077_0005, 64, 0, &[]).0, 0x75F0);
    let (_, block) = bench.call(0x0077_0005, 0x200, 0, &[]);
    assert_eq!(&block[101..106], b"\xC4\x40\xC1\x6B\xD3");
    let (_, block) = bench.call(0x0077_0005, 0x200, 0, &[]);
    assert_eq!(&block[8..17], &[0, 9, 0x1D, 0, 0, 0, 0, 60, 0]);
    assert_eq!(bench.call(0x0077_0005, 0x200, 0, &[]).0, 0x60F0);
}

#[test]
fn the_operator_receives_messages_and_names() {
    let bench = Bench::new();
    let line = |flags: u8, text: &[u8]| {
        let length = (text.len() as u16 + 10).to_be_bytes();
        [&length[..], &[0, 4, flags, 0, 0, 0, 0, 0], text].concat()
    };
    let parts = [line(0x10, b"\xC8\xC9"), line(8, b"\xD5\xD6"), line(0, b"\xE8\xD6")].concat();
    let length = parts.len() as u8 + 12;
    let message = [&[0, length, 0, 1, 0xD4, 0xC4, 0xC2, 0x40, 0, 0, 0, 1], &parts[..]].concat();
    let event = [&[0, length + 6, 2, 0, 0, 0], &message[..]].concat();
    let (response, block) =
        bench.call(0x0076_0005, event.len() as u16 * 2 + 8, 0, &event.repeat(2));
    assert_eq!((response, block[11], block[11 + event.len()]), (0x0020, 0x80, 0x80));
    assert_eq!(bench.operator.take(), ["HI", "YO", "HI", "YO"]);

    let mut event = [0x40; 80];
    event[..3].copy_from_slice(&[0, 80, 0x0B]);
    event[8..10].copy_from_slice(b"\xE9\xD6");
    event[24..26].copy_from_slice(b"\xE2\xF1");
    event[40..48].copy_from_slice(&0x1234_u64.to_be_bytes());
    assert_eq!(bench.call(0x0076_0005, 88, 0, &event).0, 0x0020);
    assert_eq!(bench.operator.take(), ["ZO/S1//1234"]);
}
