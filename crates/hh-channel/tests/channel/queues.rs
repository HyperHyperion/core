// SPDX-License-Identifier: QPL-1.0

//! Tests of the data queues, with a device that sends each packet back.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hh_channel::{
    ChannelMode, ChannelPath, Command, ControlUnit, DeviceLine, Indicators, Interruption, Outcome,
    PathFlags, QueueControl, QueueError, RequestFlags, Sense, StateChange, StatusFlags, Subchannel,
    Transfer, UnitStatus,
};

use super::support::{Bench, PARAMETER};

/// The command that supplies the queues.
const ESTABLISH: u8 = 0x1B;
/// The command that activates the queues.
const ACTIVATE: u8 = 0x1F;
/// The state blocks and the storage lists of the input queue and of the output queue.
const STATES: [u64; 2] = [0x4000, 0x4100];
const LISTS: [u64; 2] = [0x5000, 0x5400];
/// The lists of elements. Each queue has two buffers.
const BUFFERS: [u64; 2] = [0x6000, 0x6400];
/// The areas for the data.
const DATA: [u64; 2] = [0x8000, 0xA000];
/// The queue descriptor record and the information block.
const RECORD: u64 = 0x2000;
const INFORMATION: u64 = 0x3000;

/// A device that puts each packet of the output queue into the input queue. The first byte of a
/// packet is its length.
struct Echo {
    sense: Sense,
    queues: Arc<QueueControl>,
}

impl ControlUnit for Echo {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn is_immediate(&self, code: u8) -> bool {
        code == ACTIVATE
    }

    fn channel_path(&self) -> ChannelPath {
        ChannelPath { kind: ChannelPath::NETWORK, identifier: Some(0x42), link_address: 0 }
    }

    fn queues(&self) -> Option<Arc<QueueControl>> {
        Some(Arc::clone(&self.queues))
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.code == ESTABLISH {
            return match data.establish_queues(&self.queues) {
                Ok(()) => UnitStatus::COMPLETE,
                Err(_) => self.sense.fail(Sense::COMMAND_REJECT),
            };
        }
        let Some(mut queues) = data.activate_queues(&self.queues) else {
            return self.sense.fail(Sense::COMMAND_REJECT);
        };
        while queues.wait(Duration::from_secs(10)) {
            while let Some(mut output) = queues.next_output() {
                let Some(mut input) = queues.next_input() else { break };
                let result = loop {
                    let mut packet = vec![0];
                    let length = output.take(&mut packet).map(|()| packet[0]);
                    let result = length.and_then(|length| {
                        packet.resize(length.into(), 0);
                        output.take(&mut packet[1..])?;
                        input.add(&[&packet[..1], &packet[1..]])
                    });
                    if result != Ok(true) || !output.next_element() {
                        break result;
                    }
                };
                queues.finish_output(&output, result == Ok(true));
                queues.finish_input(input);
            }
        }
        UnitStatus::COMPLETE
    }
}

/// A machine with the device.
struct QueueBench {
    bench: Bench,
    subchannel: Arc<Subchannel>,
    queues: Arc<QueueControl>,
}

impl QueueBench {
    /// Makes the machine, and stores the control blocks.
    fn new() -> Self {
        let bench = Bench::new(ChannelMode::ZArchitecture);
        let queues = Arc::new(QueueControl::new(1, 1));
        let unit = Echo { sense: Sense::new(4), queues: Arc::clone(&queues) };
        let line = DeviceLine::default();
        let control = Arc::clone(&queues);
        line.on_reset(move || control.call());
        // This device replaces the usual one.
        let subchannel = bench.channels.attach(0, super::support::DEVICE, &line, Box::new(unit));
        bench.modify(PathFlags::ENABLED, 0);
        // One queue for each direction. A descriptor has 8 words.
        bench.store(RECORD as u32, 0x0000_0000_0001_0001);
        bench.store(RECORD as u32 + 8, 0x0008_0008_0000_0000);
        bench.store(RECORD as u32 + 0x30, INFORMATION);
        for queue in 0..2 {
            let descriptor = RECORD as u32 + 0x40 + 0x20 * queue as u32;
            bench.store(descriptor + 8, LISTS[queue]);
            bench.store(descriptor + 16, STATES[queue]);
            for buffer in 0..2 {
                let address = BUFFERS[queue] + 0x100 * buffer;
                bench.store((LISTS[queue] + 8 * buffer) as u32, address);
            }
        }
        Self { bench, subchannel: subchannel.unwrap(), queues }
    }

    /// Stores an element of a buffer.
    ///
    /// - `queue`: 0 for input, 1 for output.
    /// - `buffer`: the position of the buffer.
    /// - `element`: the position of the element.
    /// - `first`: the flags and the length.
    fn element(&self, queue: usize, buffer: u64, element: u64, first: u64) {
        let at = (BUFFERS[queue] + 0x100 * buffer + 16 * element) as u32;
        self.bench.store(at, first);
        self.bench.store(at + 8, DATA[queue] + 0x800 * buffer + 0x80 * element);
    }

    /// Changes the state of a buffer.
    ///
    /// - `queue`: 0 for input, 1 for output.
    /// - `buffer`: the position of the buffer.
    /// - `state`: the state.
    fn set_state(&self, queue: usize, buffer: u64, state: u8) {
        self.bench.storage.store(STATES[queue] + buffer, state).unwrap();
    }

    /// Supplies and activates the queues.
    fn activate(&self) {
        self.bench.program(&[(ESTABLISH, 0x60, 0x1000, RECORD as u32), (ACTIVATE, 0x20, 0, 0)]);
        assert_eq!(self.bench.start(RequestFlags::default()), Outcome::Accepted);
        let limit = Instant::now() + Duration::from_secs(20);
        while !self.queues.is_active() {
            assert!(Instant::now() < limit, "the queues are not active");
            std::thread::yield_now();
        }
    }

    /// Gives an output buffer to the device, and waits for the interruption.
    ///
    /// - `buffer`: the position of the buffer.
    fn send(&self, buffer: u64) -> Interruption {
        self.set_state(1, buffer, 0x62);
        self.subchannel.queues().unwrap().call();
        self.bench.interruption()
    }

    /// Returns the first bytes of an element.
    ///
    /// - `buffer`: the position of the input buffer.
    /// - `element`: the position of the element.
    fn first_word(&self, buffer: u64, element: u64) -> u64 {
        let bytes = self.bench.read(BUFFERS[0] + 0x100 * buffer + 16 * element, 8);
        u64::from_be_bytes(bytes.try_into().unwrap())
    }
}

#[test]
fn packets_go_through_the_queues() {
    let machine = QueueBench::new();
    let bench = &machine.bench;
    let (path, _) = machine.subchannel.store();
    assert_eq!((path.path_identifiers[0], machine.subchannel.channel_path().kind), (0x42, 0x11));
    assert!(path.flags.contains(PathFlags::QUEUES));
    machine.activate();
    assert_eq!(bench.read(INFORMATION, 4), [0, 0, 0x80, 0x40]);
    assert!(machine.subchannel.store().1.flags.contains(StatusFlags::QUEUES_ACTIVE));

    // The output has one packet in two elements, and one in one element.
    for (element, first) in [0x60, 0x50, 0x4000_0000_0000_0003].into_iter().enumerate() {
        machine.element(1, 0, element as u64, first);
    }
    bench.store(DATA[1] as u32, 0xB0AA_0000_0000_0000);
    bench.store(DATA[1] as u32 + 0x80, 0xBB00_0000_0000_0000);
    bench.store(DATA[1] as u32 + 0x100, 0x03CC_DD00_0000_0000);
    for element in 0..16 {
        machine.element(0, 0, element, 0x58);
    }
    machine.set_state(0, 0, 0x41);
    let interruption = machine.send(0);
    assert!(!interruption.is_for_queues);
    let status = machine.subchannel.test().1.unwrap().status;
    assert_eq!((status.channel.0, status.flags.0 & 0xF01F), (0x80, 0xC009));
    // The test of the subchannel does not change the state of the queues.
    assert!(machine.subchannel.store().1.flags.contains(StatusFlags::QUEUES_ACTIVE));

    // The input has the same packets, in elements with a different size.
    assert_eq!(machine.first_word(0, 0), 0x0400_0000_0000_0058);
    assert_eq!(machine.first_word(0, 1), 0x0C00_0000_0000_0058);
    assert_eq!(machine.first_word(0, 2), 0x4C00_0000_0000_0003);
    assert_eq!(bench.read(DATA[0], 2), [0xB0, 0xAA]);
    assert_eq!(bench.read(DATA[0] + 0x80 + 8, 1), [0xBB]);
    assert_eq!(bench.read(DATA[0] + 0x100, 3), [3, 0xCC, 0xDD]);
    assert_eq!((bench.read(STATES[0], 1), bench.read(STATES[1], 1)), (vec![0x82], vec![0xA1]));

    assert_eq!(machine.subchannel.halt(), Outcome::Accepted);
    let status = bench.status().status;
    assert!(!machine.queues.is_active() && !status.flags.contains(StatusFlags::QUEUES_ACTIVE));
}

#[test]
fn indicators_replace_the_test_of_the_subchannel() {
    const SUMMARY: u64 = 0x7000;
    const DEVICE: u64 = 0x7008;
    let machine = QueueBench::new();
    let storage = &machine.bench.storage;
    let mut indicators = Indicators {
        summary: SUMMARY,
        summary_key: 0,
        device: storage.size(),
        device_key: 0,
        class: 5,
    };
    let set = |indicators| machine.queues.set_indicators(storage, Some(indicators));
    assert_eq!(set(indicators), Err(QueueError::Address));
    indicators.device = DEVICE;
    set(indicators).unwrap();
    machine.activate();
    machine.element(1, 0, 0, 0x4000_0000_0000_0003);
    machine.bench.store(DATA[1] as u32, 0x03CC_DD00_0000_0000);
    machine.element(0, 0, 0, 0x100);
    machine.set_state(0, 0, 0x41);
    let interruption = machine.send(0);
    assert!(interruption.is_for_queues);
    assert_eq!((interruption.parameter, interruption.class), (PARAMETER, 5));
    assert_eq!(machine.bench.read(SUMMARY, 9), [1, 0, 0, 0, 0, 0, 0, 0, 1]);
    // No status is pending, and the program can get the next interruption immediately.
    assert_eq!(machine.subchannel.test().0, Outcome::StatusPending);

    // The second buffer has an element with no address in main storage.
    machine.element(1, 1, 0, 0x4000_0000_0000_0003);
    machine.bench.store(BUFFERS[1] as u32 + 0x108, storage.size());
    machine.set_state(0, 1, 0x41);
    machine.send(1);
    assert_eq!(machine.bench.read(DEVICE, 1), [0x81]);
    assert_eq!(machine.bench.read(STATES[1] + 1, 1), [0xFF]);
    // The device did not use the input buffer.
    assert_eq!(machine.bench.read(STATES[0] + 1, 1), [0x41]);
}

#[test]
fn an_incorrect_record_is_an_error() {
    let machine = QueueBench::new();
    machine.bench.store(RECORD as u32 + 0x48, 0xFFFF_FFFF_0000_0000);
    let commands = [(ESTABLISH, 0x60, 0x1000, RECORD as u32), (ACTIVATE, 0x20, 0, 0)];
    let status = machine.bench.run(RequestFlags::default(), &commands).status;
    assert_eq!(status.unit, UnitStatus::FAILED);
    // The program did not supply queues.
    let status = machine.bench.run(RequestFlags::default(), &[(ACTIVATE, 0x20, 0, 0)]).status;
    assert_eq!(status.unit, UnitStatus::FAILED);
}

#[test]
fn a_cpu_examines_and_changes_many_states() {
    let machine = QueueBench::new();
    let (storage, queues) = (&machine.bench.storage, &machine.queues);
    assert_eq!(queues.states(storage, 0, 0, 1), None);
    machine.activate();
    machine.set_state(0, 127, 0x81);
    machine.set_state(0, 0, 0x81);
    let change = |next, remaining, state| Some(StateChange { next, remaining, state });
    assert_eq!(queues.states(storage, 0, 127, 5), change(1, 3, 0x81));
    assert_eq!(queues.states(storage, 1, 0, 128), change(0, 0, 0));
    assert_eq!(queues.states(storage, 2, 0, 1), None);
    assert_eq!(queues.states(storage, 0, 128, 1), None);
    // The change stops at the first buffer with a different state.
    assert_eq!(queues.set_states(storage, 0, 127, 5, 0x41), change(1, 3, 0));
    assert_eq!(machine.bench.read(STATES[0] + 127, 1), [0x41]);
    let change = queues.set_states(storage, 0, 127, 1, 0x81).unwrap();
    assert!(change.is_owned_by_device() && change.remaining == 1);
}
