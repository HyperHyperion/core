// SPDX-License-Identifier: QPL-1.0

//! Tests of the operator functions of the machine.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hh_machine::{Architecture, Machine, MachineError};
use hh_processor::{Event, Exit, IgnoreEvents, Observer};

/// Makes a machine that ignores all events.
fn machine() -> Machine {
    Machine::new(Arc::new(Mutex::new(IgnoreEvents))).unwrap()
}

#[test]
fn a_reset_clear_clears_everything_and_leaves_z_architecture() {
    let mut machine = machine();
    machine.storage().write(0x1000, &[1; 8]).unwrap();
    machine.cpu_mut().set_general_register(3, 7);
    machine.reset_clear().unwrap();
    assert_eq!(machine.architecture(), Architecture::Esa390);
    assert_eq!(machine.cpu().architecture(), "ESA/390");
    assert_eq!(machine.cpu().general_register(3), 0);
    assert_eq!(machine.storage().load::<u64>(0x1000), Ok(0));
}

#[test]
fn a_change_of_the_architecture_keeps_storage_and_registers() {
    let mut machine = machine();
    machine.storage().write(0x1000, &[1]).unwrap();
    machine.cpu_mut().set_general_register(3, 7);
    machine.set_architecture(Architecture::S370).unwrap();
    assert_eq!(machine.cpu().architecture(), "S/370");
    assert_eq!(machine.cpu().general_register(3), 7);
    assert_eq!(machine.storage().load::<u8>(0x1000), Ok(1));
}

#[test]
fn each_architecture_limits_the_size_of_main_storage() {
    let mut machine = machine();
    assert_eq!(machine.set_storage_size(0x1_0000), Err(MachineError::StorageSize(0x1_0000)));
    machine.set_architecture(Architecture::S370).unwrap();
    machine.set_storage_size(0x1_0000).unwrap();
    // ESA/390 needs more storage than this.
    machine.set_architecture(Architecture::Esa390).unwrap();
    assert_eq!(machine.storage().size(), 1 << 20);
}

/// Counts the program interruptions.
struct Counter(u32);

impl Observer for Counter {
    fn event(&mut self, _event: Event) {
        self.0 += 1;
    }
}

#[test]
fn the_observer_and_the_features_apply_to_a_new_cpu() {
    let counter = Arc::new(Mutex::new(Counter(0)));
    let mut machine = Machine::new(counter.clone()).unwrap();
    machine.set_architecture(Architecture::Esa390).unwrap();
    // The program is `BRC 15,*+4`. Both new PSWs are in ESA/390 format.
    let storage = machine.storage();
    storage.write(0x200, &[0xA7, 0xF4, 0, 2]).unwrap();
    storage.write(0x00, &[0, 8, 0, 0, 0x80, 0, 2, 0]).unwrap();
    storage.write(0x68, &[0, 0x0A, 0, 0, 0x80, 0, 0, 0]).unwrap();
    machine.set_feature("relative-immediate", false).unwrap();
    machine.cpu_mut().restart();
    assert_eq!(machine.cpu_mut().run(10), Exit::Wait { interruptible: false });
    // The program old PSW points after the branch, because it did not execute.
    assert_eq!(machine.storage().load::<u32>(0x2C), Ok(0x8000_0204));
    assert_eq!(counter.lock().unwrap().0, 1);
}

/// Makes an ESA/390 machine with two CPUs.
///
/// - `restart`: the restart new PSW for the two CPUs.
/// - `program`: the contents of main storage at the address X'200'.
fn two_cpus(restart: [u8; 8], program: &[u8]) -> Machine {
    let mut machine = machine();
    machine.set_architecture(Architecture::Esa390).unwrap();
    machine.set_cpu_count(2).unwrap();
    machine.storage().write(0, &restart).unwrap();
    machine.storage().write(0x200, program).unwrap();
    machine.cpu_mut().set_general_register(2, 1);
    machine.cpu_mut().restart();
    machine
}

/// The time limit for a run that must end before it.
const LONG: Duration = Duration::from_secs(60);

#[test]
fn the_machine_limits_the_number_of_cpus() {
    let mut machine = machine();
    assert_eq!(machine.set_cpu_count(0), Err(MachineError::CpuCount(0)));
    assert_eq!(machine.set_cpu_count(129), Err(MachineError::CpuCount(129)));
    machine.cpu_mut().set_general_register(3, 7);
    machine.set_cpu_count(3).unwrap();
    machine.set_architecture(Architecture::S370).unwrap();
    let addresses: Vec<u16> = machine.cpus().iter().map(|cpu| cpu.port().address()).collect();
    assert_eq!(addresses, [0, 1, 2]);
    assert_eq!(machine.cpu().general_register(3), 7);
}

#[test]
fn a_run_ends_when_no_cpu_can_continue() {
    // STAP 400; SIGP 0,2,6; LPSW 300. The first CPU restarts the second one, and the
    // two CPUs then enter the wait state.
    let program = [0xB2, 0x12, 0x04, 0x00, 0xAE, 0x02, 0x00, 0x06, 0x82, 0x00, 0x03, 0x00];
    for _ in 0..50 {
        let mut machine = two_cpus([0, 8, 0, 0, 0x80, 0, 2, 0], &program);
        machine.storage().write(0x300, &[0, 0x0A, 0, 0, 0x80, 0, 0, 0]).unwrap();
        machine.storage().write(0x1000, &[0x82, 0, 3, 0]).unwrap();
        // The first CPU has its PSW. Change the restart new PSW for the second CPU.
        machine.cpu_mut().run(1);
        machine.storage().write(4, &[0x80, 0, 0x10, 0]).unwrap();
        let wait = Exit::Wait { interruptible: false };
        assert_eq!(machine.run(LONG), [wait, wait]);
    }
}

#[test]
fn a_run_ends_at_the_time_limit() {
    // BC 15,200
    let mut machine = two_cpus([0, 8, 0, 0, 0x80, 0, 2, 0], &[0x47, 0xF0, 0x02, 0x00]);
    assert_eq!(machine.run(Duration::from_millis(1)), [Exit::Budget, Exit::Stopped]);
}
