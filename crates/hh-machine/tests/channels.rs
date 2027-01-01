// SPDX-License-Identifier: QPL-1.0

//! Tests of a machine with a device.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus};
use hh_machine::{Architecture, Machine};
use hh_processor::{Exit, IgnoreEvents};

/// A time limit that no test needs.
const LONG: Duration = Duration::from_secs(60);

/// A device that needs some time for each command, and then gives one byte.
struct SlowUnit(Sense);

impl ControlUnit for SlowUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.0
    }

    fn execute(&mut self, _command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if !data.wait(Duration::from_millis(50)) {
            data.put(&[0xAA]);
        }
        UnitStatus::COMPLETE
    }
}

/// Makes an S/370 machine with a device 190, and a program that reads from the device and waits
/// for the interruption.
///
/// - `cpus`: the number of CPUs.
/// - `size`: the size of main storage.
fn machine(cpus: usize, size: u64) -> Machine {
    let mut machine = Machine::new(Arc::new(Mutex::new(IgnoreEvents))).unwrap();
    machine.set_architecture(Architecture::S370).unwrap();
    machine.set_cpu_count(cpus).unwrap();
    machine.set_storage_size(size).unwrap();
    let (line, unit) = (DeviceLine::default(), Box::new(SlowUnit(Sense::new(1))));
    machine.system().channels.attach(0, 0x190, &line, unit).unwrap();
    for (address, word) in [
        // The restart new PSW.
        (0x00, 0x0008_0000_0000_0200_u64),
        // The channel address word.
        (0x48, 0x0000_0600_0000_0000),
        // The input/output new PSW: a wait state with no interruptions.
        (0x78, 0x000A_0000_0000_00D0),
        // SIO 190; LPSW 208; the PSW of a wait state with input/output interruptions.
        (0x200, 0x9C00_0190_8200_0208),
        (0x208, 0x020A_0000_0000_0BAD),
        (0x600, 0x0200_0800_0000_0001),
    ] {
        machine.storage().store(address, word).unwrap();
    }
    machine
}

#[test]
fn a_run_continues_while_a_channel_program_runs() {
    for cpus in [1, 3] {
        let mut machine = machine(cpus, 1 << 20);
        machine.cpu_mut().restart();
        let exits = machine.run(LONG);
        assert_eq!(exits[0], Exit::Wait { interruptible: false });
        assert_eq!(machine.storage().load::<u8>(0x800), Ok(0xAA));
        assert_eq!(machine.storage().load::<u32>(0xB8), Ok(0x190));
        assert!(!machine.system().channels.is_busy());
    }
}

#[test]
fn a_run_ends_if_the_cpu_does_not_permit_the_interruption() {
    let mut machine = machine(1, 1 << 20);
    machine.storage().store(0x208, 0x000A_0000_0000_0BAD_u64).unwrap();
    machine.cpu_mut().restart();
    assert_eq!(machine.run(LONG), [Exit::Wait { interruptible: false }]);
    assert_eq!(machine.system().channels.pending_classes(), 0x4000_0000);
    machine.reset().unwrap();
    assert_eq!(machine.system().channels.pending_classes(), 0);
}

#[test]
fn a_channel_uses_the_storage_of_the_machine() {
    let mut machine = machine(1, 1 << 20);
    let old = Arc::clone(machine.storage());
    let mut page = [0; 0x1000];
    old.read(0, &mut page).unwrap();
    machine.set_storage_size(2 << 20).unwrap();
    machine.storage().write(0, &page).unwrap();
    machine.cpu_mut().restart();
    machine.run(LONG);
    assert_eq!(machine.storage().load::<u8>(0x800), Ok(0xAA));
    assert_eq!(old.load::<u8>(0x800), Ok(0));
}
