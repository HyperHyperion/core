// SPDX-License-Identifier: QPL-1.0

//! Tests of the selection of CPU features.

mod support;

use hh_cpu::format::{Instruction, Rr};
use hh_cpu::{Arch, Cpu, Feature, FeatureError, FeatureSet, Installer, Opcode, S370, ZArch};
use hh_processor::Processor;
use support::Machine;

/// A feature that only this test contains. It adds one instruction, which
/// exchanges two registers.
struct Exchange(&'static str);

impl<A: Arch> Feature<A> for Exchange {
    fn name(&self) -> &'static str {
        self.0
    }

    fn facilities(&self) -> &'static [u16] {
        &[200]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["general"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Opcode::One(0x01), "XCHG", |cpu: &mut Cpu<A>, op: Rr| {
            let (first, second): (u32, u32) = (cpu.register(op.r1), cpu.register(op.r2));
            cpu.set_register(op.r1, second);
            cpu.set_register(op.r2, first);
            Ok(())
        });
    }
}

#[test]
fn a_new_feature_needs_no_change_to_the_cpu() {
    let mut features = FeatureSet::<ZArch>::default();
    features.add(&Exchange("exchange")).unwrap();
    let mut machine = Machine::with_features(&features);
    // LA 1,1; LA 2,2; XCHG 1,2; LA 0,3; STFLE 0x800; IPM 3
    machine.run("4110 0001 4120 0002 0112 4100 0003 B2B0 0800 B222 0030");
    assert_eq!((machine.gr(1), machine.gr(2)), (2, 1));
    let list = machine.read(0x800, 32);
    let facilities: Vec<_> =
        (0..256).filter(|bit| list[bit / 8] << (bit % 8) & 0x80 != 0).collect();
    assert_eq!(
        facilities,
        [
            0, 1, 2, 3, 6, 7, 8, 9, 10, 11, 13, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
            30, 31, 32, 33, 34, 35, 37, 40, 41, 42, 43, 44, 45, 47, 48, 49, 50, 51, 52, 53, 57, 58,
            61, 66, 73, 75, 76, 77, 80, 84, 129, 134, 135, 145, 148, 152, 165, 192, 193, 198, 199,
            200
        ]
    );
    assert_eq!((machine.gr(0), machine.gr(3) >> 28), (3, 0));
}

#[test]
fn instructions_of_a_feature_that_is_off_do_not_exist() {
    let mut features = FeatureSet::<S370>::default();
    let mut machine = Machine::with_features(&features);
    machine.run("A728 0005");
    assert_eq!(machine.take_codes(), [1]);

    features.set("relative-immediate", true).unwrap();
    let mut machine = Machine::with_features(&features);
    machine.run("A728 0005");
    assert_eq!(machine.gr(2), 5);
}

#[test]
fn incorrect_selections_are_errors() {
    let mut features = FeatureSet::<ZArch>::default();
    assert_eq!(features.set("none", true), Err(FeatureError::Unknown("none".into())));
    features.add(&Exchange("exchange")).unwrap();
    assert_eq!(features.add(&Exchange("exchange")), Err(FeatureError::Duplicate("exchange")));
    features.add(&Exchange("second")).unwrap();
    assert_eq!(
        features.build().unwrap_err(),
        FeatureError::Conflict { opcode: Opcode::One(1), features: ["exchange", "second"] }
    );
    features.set("second", false).unwrap();
    features.set("general", false).unwrap();
    assert!(matches!(
        features.build().unwrap_err(),
        FeatureError::Missing { requires: "general", .. }
    ));
}

#[test]
fn the_set_describes_its_instructions() {
    let set = FeatureSet::<ZArch>::default().build().unwrap();
    let describe = |bytes: u64| set.describe(Instruction(bytes << 16));
    assert_eq!(describe(0xA72C_0002_0000), Some(("MHI", "relative-immediate")));
    assert_eq!(describe(0xE340_1000_0004), Some(("LG", "z-architecture")));
    assert_eq!(describe(0xB222_0040_0000), Some(("IPM", "general")));
    assert_eq!(describe(0x0000_0000_0000), None);
    assert!(set.instructions().count() > 150);
}

#[test]
fn a_cpu_is_an_object_for_the_machine() {
    let mut machine = Machine::<ZArch>::new();
    machine.run("0000");
    let cpu: Box<dyn Processor> = Box::new(machine.cpu);
    assert_eq!((cpu.architecture(), cpu.psw().len()), ("z/Arch", 16));
}
