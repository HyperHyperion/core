// SPDX-License-Identifier: QPL-1.0

//! Tests of the initial program load, and of a machine that runs until an interrupt.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hh_channel::{ChannelStatus, Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_machine::{Architecture, Image, LoadError, LoadOptions, Machine};
use hh_processor::signals::{Order, Response};
use hh_processor::system::LoadDevice;
use hh_processor::{Event, Exit, IgnoreEvents, Observer};
use hh_storage::KeyBlock;

/// A device with records. Each read command gives the next record. Without a record, the
/// device needs the operator.
struct Records {
    sense: Sense,
    records: Vec<Vec<u8>>,
}

impl ControlUnit for Records {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn execute(&mut self, _command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if self.records.is_empty() {
            return self.sense.fail(0x40);
        }
        data.put(&self.records.remove(0));
        UnitStatus::COMPLETE
    }
}

/// Makes a machine with the device 00C and one or more CPUs.
///
/// - `architecture`: the architecture.
/// - `cpus`: the number of CPUs.
/// - `observer`: receives the events.
/// - `records`: the records on the device.
fn machine(
    architecture: Architecture,
    cpus: usize,
    observer: Arc<Mutex<dyn Observer>>,
    records: &[&[u8]],
) -> Machine {
    let mut machine = Machine::new(observer).unwrap();
    machine.set_architecture(architecture).unwrap();
    machine.set_cpu_count(cpus).unwrap();
    let records = records.iter().map(|record| record.to_vec()).collect();
    let unit = Box::new(Records { sense: Sense::new(1), records });
    machine.system().channels.attach(0, 0x00C, &DeviceLine::default(), unit).unwrap();
    machine
}

/// Returns the first record: a PSW, a read command for the program, and a command without
/// effect.
///
/// - `psw`: the PSW.
fn first_record(psw: u64) -> Vec<u8> {
    [psw, 0x0200_0200_2000_0050, 0].map(u64::to_be_bytes).concat()
}

/// LA 1,ABC; LPSW 208; a PSW for the disabled wait state.
const PROGRAM: [u8; 16] =
    [0x41, 0x10, 0x0A, 0xBC, 0x82, 0, 0x02, 0x08, 0, 0x0A, 0, 0, 0, 0, 0x0B, 0xAD];

#[test]
fn a_load_starts_the_program_in_each_architecture() {
    for (architecture, psw, address) in [
        // In BC mode, the PSW receives the device address.
        (Architecture::S370, 0x0000_0000_0000_0200_u64, 0x02),
        (Architecture::S370, 0x0008_0000_0000_0200, 0xBA),
        (Architecture::Esa390, 0x0008_0000_0000_0200, 0),
        (Architecture::ZArch, 0x0008_0000_0000_0200, 0),
    ] {
        let first = first_record(psw);
        let mut program = PROGRAM;
        if address == 2 {
            // The wait state in BC mode has no interruption code.
            program[9] = 0x02;
        }
        let observer = Arc::new(Mutex::new(IgnoreEvents));
        let mut machine = machine(architecture, 1, observer, &[&first, &program]);
        machine.cpu_mut().set_general_register(7, 7);
        let options = LoadOptions { clear: true, ..LoadOptions::default() };
        machine.load(0, 0x00C, options).unwrap();
        if address == 0 {
            assert_eq!(machine.architecture(), Architecture::Esa390);
            assert_eq!(machine.storage().load::<u32>(0xB8), Ok(0x0001_0000));
        } else {
            assert_eq!(machine.storage().load::<u16>(address), Ok(0x00C));
        }
        assert_eq!(
            machine.run(Duration::from_secs(60)),
            [Exit::Wait { interruptible: false }],
            "{architecture:?}"
        );
        assert_eq!(machine.cpu().general_register(1), 0xABC);
        assert_eq!(machine.cpu().general_register(7), 0);
        // The load accepted the interruption of the device.
        assert_eq!(machine.system().channels.pending_classes(), 0);
    }
}

#[test]
fn a_load_can_give_registers_to_a_different_cpu() {
    let first = first_record(0x0008_0000_0000_0200);
    let observer = Arc::new(Mutex::new(IgnoreEvents));
    let mut machine = machine(Architecture::S370, 2, observer, &[&first, &PROGRAM]);
    let registers = Some([0xC1C2_C3C4; 16]);
    machine.load(0, 0x00C, LoadOptions { cpu: 1, registers, ..LoadOptions::default() }).unwrap();
    let exits = machine.run(Duration::from_secs(60));
    assert_eq!(exits, [Exit::Stopped, Exit::Wait { interruptible: false }]);
    assert_eq!(machine.cpus()[1].general_register(2), 0xC1C2_C3C4);
    assert_eq!(machine.cpus()[1].general_register(1), 0xABC);
}

#[test]
fn a_load_that_fails_tells_the_reason() {
    let observer = Arc::new(Mutex::new(IgnoreEvents));
    let mut machine = machine(Architecture::S370, 1, observer, &[&first_record(0xFF)]);
    let options = LoadOptions::default();
    assert_eq!(machine.load(0, 0x00D, options), Err(LoadError::NoDevice(0x00D)));
    let no_cpu = LoadOptions { cpu: 1, ..options };
    assert_eq!(machine.load(0, 0x00C, no_cpu), Err(LoadError::NoCpu(1)));
    // The second read command finds no record.
    let error = machine.load(0, 0x00C, options).unwrap_err();
    let (unit, channel) = (UnitStatus::FAILED, ChannelStatus::default());
    assert_eq!(error, LoadError::Device { unit, channel, sense: [0x40, 0, 0, 0] });
    assert_eq!(error.to_string(), "the device ended with status 0E00 and sense 40000000");
    assert_eq!(machine.run(Duration::from_secs(60)), [Exit::Stopped]);
}

#[test]
fn a_load_examines_the_psw() {
    // ESA/390 has no BC mode.
    let first = first_record(0x0000_0000_0000_0200);
    let observer = Arc::new(Mutex::new(IgnoreEvents));
    let mut machine = machine(Architecture::Esa390, 1, observer, &[&first, &PROGRAM]);
    let error = machine.load(0, 0x00C, LoadOptions::default()).unwrap_err();
    assert!(matches!(error, LoadError::Psw(_)));
    assert_eq!(machine.run(Duration::from_secs(60)), [Exit::Stopped]);
}

/// Records each halt and each message.
#[derive(Default)]
struct Halts(Vec<(u16, Exit, Vec<u8>)>, Vec<String>);

impl Observer for Halts {
    fn event(&mut self, _event: Event) {}

    fn halted(&mut self, cpu: u16, reason: Exit, psw: &[u8]) {
        self.0.push((cpu, reason, psw.to_vec()));
    }

    fn message(&mut self, text: &str) {
        self.1.push(text.to_owned());
    }
}

/// Waits until a condition is true. The test fails after one minute.
///
/// - `condition`: the condition.
fn wait_until(condition: impl Fn() -> bool) {
    let begin = Instant::now();
    while !condition() {
        assert!(begin.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_machine_serves_the_operator_until_an_interrupt() {
    for cpus in [1, 2] {
        let halts = Arc::new(Mutex::new(Halts::default()));
        let mut machine = machine(Architecture::S370, cpus, halts.clone(), &[]);
        for (address, word) in [
            // The restart new PSW: a wait state with external interruptions.
            (0x00, 0x010A_0000_0000_0000_u64),
            // The interval timer, with much time.
            (0x50, 0x7FFF_FFFF_0000_0000),
            // The external new PSW: a disabled wait state.
            (0x58, 0x000A_0000_0000_0EEE),
        ] {
            machine.storage().store(address, word).unwrap();
        }
        let interrupter = machine.interrupter();
        // An interrupt from before the call is not lost.
        interrupter.interrupt();
        assert_eq!(machine.serve(), vec![Exit::Stopped; cpus]);

        let system = Arc::clone(machine.shared_system());
        let exits = thread::scope(|scope| {
            let server = scope.spawn(|| machine.serve());
            assert_eq!(system.signals.order(0, Order::Restart), Response::Accepted);
            assert_eq!(system.signals.order(9, Order::Restart), Response::NotOperational);
            wait_until(|| system.signals.is_operating(0) == Some(true));
            system.press_interrupt_key();
            wait_until(|| !halts.lock().unwrap().0.is_empty());
            interrupter.interrupt();
            server.join().unwrap()
        });
        let wait = Exit::Wait { interruptible: false };
        assert_eq!(exits[0], wait);
        assert_eq!(machine.storage().load::<u16>(0x86), Ok(0x0040));
        assert!(!system.has_interrupt_key());

        // The observer does not receive the same halt again.
        interrupter.interrupt();
        machine.serve();
        let psw = 0x000A_0000_0000_0EEE_u64.to_be_bytes().to_vec();
        assert_eq!(halts.lock().unwrap().0, [(0, wait, psw)]);
    }
}

#[test]
fn the_service_processor_loads_a_program_without_a_device() {
    let halts = Arc::new(Mutex::new(Halts::default()));
    let mut machine = machine(Architecture::ZArch, 2, halts, &[]);
    let options = LoadOptions { cpu: 1, clear: true, registers: None };
    let images = [(0, first_record(0x0008_0000_8000_0200)), (0x200, PROGRAM.to_vec())]
        .map(|(address, bytes)| Image { address, bytes });
    machine.load_images(&images, options).unwrap();
    // The program starts in ESA/390.
    assert_eq!(machine.architecture(), Architecture::Esa390);
    assert_eq!(machine.storage().keys().get(0x200, KeyBlock::FourK).bits(), 6);
    machine.run(Duration::from_secs(10));
    assert_eq!(machine.cpus()[1].general_register(1), 0xABC);

    let end = machine.storage().size();
    let image = Image { address: end - 8, bytes: PROGRAM.to_vec() };
    assert_eq!(machine.load_images(&[image], options), Err(LoadError::Storage(end + 7)));
    assert!(matches!(machine.load_images(&[], options), Err(LoadError::Psw(_))));
    let options = LoadOptions { cpu: 2, ..options };
    assert_eq!(machine.load_images(&images, options), Err(LoadError::NoCpu(2)));
}

#[test]
fn a_program_starts_the_system_again_from_its_device() {
    // DIAG 2,3,308
    let (first, again) = (first_record(0x0008_0000_0000_0200), [0x83, 0x23, 0x03, 0x08]);
    let halts = Arc::new(Mutex::new(Halts::default()));
    let records: [&[u8]; 4] = [&first, &again, &first, &PROGRAM];
    let mut machine = machine(Architecture::ZArch, 2, halts.clone(), &records);
    machine.storage().store(0x1000, 5_u8).unwrap();
    // Function 3 clears main storage.
    let options = LoadOptions { cpu: 1, clear: false, registers: Some([3; 16]) };
    machine.load(0, 0x00C, options).unwrap();
    let wait = Exit::Wait { interruptible: false };
    assert_eq!(machine.run(Duration::from_secs(60)), [Exit::Stopped, wait]);
    assert_eq!(machine.storage().load(0x1000), Ok(0_u8));
    assert_eq!(machine.cpus()[1].general_register(1), 0xABC);
    let message = "the program starts the system again from device 0:000C";
    assert_eq!(halts.lock().unwrap().1, [message]);

    // The device has no more records.
    machine.storage().write(0x200, &again).unwrap();
    machine.load_images(&[], LoadOptions { registers: Some([7; 16]), ..options }).unwrap();
    machine.system().set_load_device(Some(LoadDevice { set: 0, number: 0x00C }));
    assert_eq!(machine.run(Duration::from_secs(60)), [Exit::Stopped; 2]);
    let messages = &halts.lock().unwrap().1;
    assert!(messages[2].starts_with("the program cannot start the system again"), "{messages:?}");
}

#[test]
fn a_program_resets_the_machine_and_continues_in_storage() {
    let halts = Arc::new(Mutex::new(Halts::default()));
    let mut machine = machine(Architecture::ZArch, 1, halts, &[]);
    // LA 4,200; ST 4,4; DIAG 1,1,308
    let program = vec![0x41, 0x40, 0x02, 0x00, 0x50, 0x40, 0x00, 0x04, 0x83, 0x11, 0x03, 0x08];
    let images =
        [(0, first_record(0x0008_0000_0000_0300)), (0x200, PROGRAM.to_vec()), (0x300, program)]
            .map(|(address, bytes)| Image { address, bytes });
    let options = LoadOptions { registers: Some([1; 16]), ..LoadOptions::default() };
    machine.load_images(&images, options).unwrap();
    let wait = Exit::Wait { interruptible: false };
    assert_eq!(machine.run(Duration::from_secs(60)), [wait]);
    assert_eq!(machine.cpu().general_register(1), 0xABC);
}
