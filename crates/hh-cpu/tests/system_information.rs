// SPDX-License-Identifier: QPL-1.0

//! Tests of the instructions that describe the machine and its topology.

mod support;

use std::sync::Arc;

use hh_cpu::{Arch, Cpu, Esa390, FeatureSet, ZArch};
use hh_processor::system::{Identity, System};
use hh_processor::{Processor, code_page};
use support::{Machine, hex};

/// The address of the block.
const BLOCK: u64 = 0x3000;

/// Executes `STSI`, and returns the condition code.
///
/// - `machine`: the CPU.
/// - `first`, `second`: the contents of the registers 0 and 1.
fn store<A: Arch>(machine: &mut Machine<A>, first: u32, second: u32) -> u8 {
    machine.write(BLOCK, &[0xFF; 0x1000]);
    machine.cpu.set_general_register(0, first.into());
    machine.cpu.set_general_register(1, second.into());
    machine.cpu.set_general_register(5, BLOCK);
    machine.run("B27D 5000");
    assert_eq!(machine.take_codes(), [1]);
    machine.read(A::PROGRAM.old + 2, 1)[0] >> 4 & 3
}

/// Reads characters from the block.
fn text<A: Arch>(machine: &Machine<A>, offset: u64, length: usize) -> String {
    code_page::to_host(&machine.read(BLOCK + offset, length))
}

/// Makes a machine in which the CPU has the address 3, and two more CPUs.
///
/// - `system`: the data that the CPUs share.
/// - returns: the CPU, and the CPUs that do not run.
fn three_cpus(system: &Arc<System>) -> (Machine<ZArch>, [Cpu<ZArch>; 2]) {
    let mut machine = Machine::<ZArch>::new();
    let instructions = Arc::new(FeatureSet::default().build().unwrap());
    machine.cpu.connect(system, 3);
    let others = [0, 70].map(|address| {
        let mut cpu =
            Cpu::new(Arc::clone(&machine.storage), Arc::default(), Arc::clone(&instructions));
        cpu.connect(system, address);
        cpu
    });
    (machine, others)
}

#[test]
fn the_current_level_is_the_partition() {
    let mut machine = Machine::<Esa390>::new();
    assert_eq!(store(&mut machine, 0, 0), 0);
    assert_eq!(machine.gr(0), 0x2000_0000);
    // The block does not change.
    assert_eq!(machine.read(BLOCK, 1), [0xFF]);

    let system = Arc::<System>::default();
    system.set_identity(Identity { partition: None, ..Identity::default() });
    machine.cpu.connect(&system, 0);
    store(&mut machine, 0, 0);
    assert_eq!(machine.gr(0), 0x1000_0000);
    assert_eq!(store(&mut machine, 0x2000_0002, 2), 3);
}

#[test]
fn incorrect_requests_have_no_result() {
    let mut machine = Machine::<Esa390>::new();
    for (first, second) in
        [(0x1000_0001, 2), (0x1000_0003, 1), (0x3000_0002, 2), (0x3FFF_FFFF, 2), (0xF000_0001, 2)]
    {
        assert_eq!(store(&mut machine, first, second), 3);
        assert_eq!(machine.read(BLOCK, 1), [0xFF]);
    }
    // A reserved bit is on, or the address is not on a page boundary.
    for (first, second, program) in [
        (0x1000_0101, 1, "B27D 5000"),
        (1 << 28 | 1, 1 << 16 | 1, "B27D 5000"),
        (1 << 28 | 1, 1, "B27D 5008"),
    ] {
        machine.cpu.set_general_register(0, first);
        machine.cpu.set_general_register(1, second);
        machine.run(program);
        assert_eq!(machine.take_codes(), [6]);
    }
}

#[test]
fn the_machine_has_names_and_numbers() {
    let system = Arc::default();
    let (mut machine, _others) = three_cpus(&system);
    system.set_identity(Identity {
        serial: 0xABCDEF,
        machine_type: 0x3931,
        model: "A MODEL WITH A LONG NAME".to_owned(),
        ..Identity::default()
    });
    assert_eq!(store(&mut machine, 0x1000_0001, 1), 0);
    assert_eq!(text(&machine, 32, 20), "HRC             3931");
    assert_eq!(text(&machine, 80, 36), "0000000000ABCDEFZZ  A MODEL WITH A L");
    // The special types of CPUs have the same speed.
    assert_eq!(machine.read(BLOCK, 1), [0x80]);
    assert_eq!(machine.read(BLOCK + 160, 5), [100; 5]);

    // This CPU of the partition
    assert_eq!(store(&mut machine, 0x2000_0002, 1), 0);
    assert_eq!(text(&machine, 80, 20), "0000000000ABCDEFZZ  ");
    assert_eq!(machine.read(BLOCK + 100, 4), hex("0003 0003"));
}

#[test]
fn the_guest_can_count_the_cpus() {
    let system = Arc::default();
    let (mut machine, others) = three_cpus(&system);
    let counts = hex("0080 0003 0000 007D");
    assert_eq!(store(&mut machine, 0x1000_0002, 2), 0);
    assert_eq!(machine.read(BLOCK + 36, 8), counts);
    // Two CPUs have 95 percent of the speed of two separate CPUs. All factors are present.
    assert_eq!(machine.read(BLOCK + 44, 2), [0, 95]);
    assert_ne!(machine.read(BLOCK + 44 + 126 * 2, 2), [0, 0]);

    assert_eq!(store(&mut machine, 0x2000_0002, 2), 0);
    assert_eq!(machine.read(BLOCK + 32, 4), hex("0001 0040"));
    assert_eq!(machine.read(BLOCK + 36, 8), counts);
    assert_eq!(text(&machine, 44, 8), "HERCULES");
    drop(others);
    store(&mut machine, 0x2000_0002, 2);
    assert_eq!(machine.read(BLOCK + 38, 2), [0, 1]);
}

/// Executes `PTF`, and returns the condition code.
///
/// - `machine`: the CPU.
/// - `function`: the function code.
fn topology_function(machine: &mut Machine<ZArch>, function: u64) -> u8 {
    machine.cpu.set_general_register(4, function);
    machine.run("B9A2 0040");
    assert_eq!(machine.take_codes(), [1]);
    machine.read(0x152, 1)[0] >> 4 & 3
}

#[test]
fn the_topology_has_a_mask_of_the_cpus() {
    let system = Arc::default();
    let (mut machine, _others) = three_cpus(&system);
    assert_eq!(topology_function(&mut machine, 0), 2);
    assert_eq!(machine.gr(4), 0x100);
    assert_eq!(topology_function(&mut machine, 2), 0);
    assert_eq!(topology_function(&mut machine, 1), 0);
    assert_eq!(topology_function(&mut machine, 2), 1);
    assert_eq!(topology_function(&mut machine, 2), 0);

    topology_function(&mut machine, 0);
    topology_function(&mut machine, 1);
    assert_eq!(store(&mut machine, 0xF000_0001, 2), 0);
    let expected = "0000 0038 0000 0000 0103 0002 0000 0000  0100 0000 0000 0001
        0000 0000 0200 0000 9000 0000 0000 0000  0000 0000 0200 0040 0200 0000 0000 0000";
    assert_eq!(machine.read(BLOCK, 0x38), hex(expected));
    // The instruction also reported the change.
    assert_eq!(topology_function(&mut machine, 2), 0);

    machine.cpu.set_general_register(4, 3);
    machine.run("B9A2 0040");
    assert_eq!(machine.take_codes(), [6]);
}
