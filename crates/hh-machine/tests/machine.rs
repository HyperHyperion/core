// SPDX-License-Identifier: QPL-1.0

//! Tests of the operator functions of the machine.

use std::sync::{Arc, Mutex};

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
