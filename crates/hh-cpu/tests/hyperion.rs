// SPDX-License-Identifier: QPL-1.0

//! Compares the results of instructions with results from Hyperion.
//!
//! Each line of a data file is one instruction:
//!
//! `mnemonic instruction at=address psw=bits values -> psw=bits branch code=n dxc=n values`
//!
//! - `psw` is the byte with the condition code and the program mask.
//! - A value is `r1=number` for a general register, `f1=number` for a floating-point
//!   register, `v1=number` for a vector register, `fpc=number` for the
//!   floating-point-control register, or `address=bytes` for a doubleword in storage. All others are zero before the instruction.
//! - After the arrow are the results. A value that is not there did not change.
//! - `branch` is there if the instruction branched. The target of each branch is 6
//!   bytes after the next instruction.
//! - `code` is the program interruption code, and `dxc` the data-exception code.

mod support;

use std::collections::BTreeMap;

use hh_cpu::float::FloatControl;
use hh_cpu::format::{Register, VectorRegister};
use hh_cpu::vector::Vector;
use hh_cpu::{Arch, Cr0, FeatureSet, ZArch};
use hh_processor::Processor;
use support::{Machine, hex, running_psw};

/// The place of a value: a register or a doubleword in storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Register(u8),
    Float(u8),
    Vector(u8),
    FloatControl,
    Storage(u64),
}

/// One side of a line: the named numbers and the values.
#[derive(Debug, Default, PartialEq, Eq)]
struct State {
    fields: BTreeMap<String, u64>,
    values: BTreeMap<Place, u128>,
}

impl State {
    /// Reads the fields and the values.
    ///
    /// - `text`: one side of a line.
    fn parse<'a>(text: impl Iterator<Item = &'a str>) -> Self {
        let mut state = Self::default();
        for item in text {
            let (name, number) = item.split_once('=').unwrap_or((item, "1"));
            let number = u128::from_str_radix(number, 16).unwrap();
            if name == "fpc" {
                state.values.insert(Place::FloatControl, number);
            } else if let Some(register) = name.strip_prefix('r') {
                state.values.insert(Place::Register(register.parse().unwrap()), number);
            } else if let Some(register) = name.strip_prefix('f') {
                state.values.insert(Place::Float(register.parse().unwrap()), number);
            } else if let Some(register) = name.strip_prefix('v') {
                state.values.insert(Place::Vector(register.parse().unwrap()), number);
            } else if let Ok(address) = u64::from_str_radix(name, 16) {
                state.values.insert(Place::Storage(address), number);
            } else {
                state.fields.insert(name.to_owned(), number as u64);
            }
        }
        state
    }
}

/// Writes values to the machine.
fn write(machine: &mut Machine<ZArch>, values: impl Iterator<Item = (Place, u128)>) {
    for (place, value) in values {
        match place {
            Place::Register(number) => {
                machine.cpu.set_register(Register::new(number), value as u64)
            }
            Place::Float(number) => {
                machine.cpu.set_float_register(Register::new(number), value as u64);
            }
            Place::Vector(number) => {
                machine.cpu.set_vector(VectorRegister::new(number), Vector::from_bits(value));
            }
            Place::FloatControl => machine.cpu.float_control = FloatControl(value as u32),
            Place::Storage(address) => machine.write(address, &(value as u64).to_be_bytes()),
        }
    }
}

/// Executes one instruction, and returns the results in the format of the file.
///
/// - `machine`: a machine on which all registers and the operand are zero.
/// - `instruction`: the bytes of the instruction.
/// - `before`: the values before the instruction.
/// - `area`: the places to examine.
fn execute(
    machine: &mut Machine<ZArch>,
    instruction: &[u8],
    before: &State,
    area: &[Place],
) -> State {
    let address = before.fields["at"];
    let mut psw = running_psw::<ZArch>(address);
    psw[2] = before.fields["psw"] as u8;
    machine.write(ZArch::RESTART.new, &psw);
    machine.write(address, instruction);
    // The machine stores the data-exception code after a data exception only.
    machine.write(0x90, &[0; 4]);
    write(machine, before.values.iter().map(|(&place, &value)| (place, value)));
    machine.cpu.restart();
    machine.cpu.run(1);

    let mut after = State::default();
    let mut psw = [0; 16];
    ZArch::encode_psw(&machine.cpu.psw, 0, &mut psw);
    if let [code] = machine.take_codes()[..] {
        after.fields.insert("code".to_owned(), code.into());
        psw = machine.read(ZArch::PROGRAM.old, 16).try_into().unwrap();
    }
    after.fields.insert("psw".to_owned(), (psw[2] & 0x3F).into());
    let code = u32::from_be_bytes(machine.read(0x90, 4).try_into().unwrap());
    if code != 0 {
        after.fields.insert("dxc".to_owned(), code.into());
    }
    let next = address + instruction.len() as u64;
    match u64::from_be_bytes(*psw.last_chunk().unwrap()) {
        target if target == next => {}
        target if target == next + 6 => _ = after.fields.insert("branch".to_owned(), 1),
        other => panic!("the next instruction is at {other:X}"),
    }
    for &place in area {
        let value = match place {
            Place::Register(number) => machine.cpu.general_register(number.into()).into(),
            Place::Float(number) => machine.cpu.float_register(Register::new(number)).into(),
            Place::Vector(number) => machine.cpu.vector(VectorRegister::new(number)).bits(),
            Place::FloatControl => machine.cpu.float_control.0.into(),
            Place::Storage(address) => {
                u64::from_be_bytes(machine.read(address, 8).try_into().unwrap()).into()
            }
        };
        if value != before.values.get(&place).copied().unwrap_or(0) {
            after.values.insert(place, value);
        }
    }
    after
}

/// Executes each instruction of a data file, and compares the results.
///
/// - `data`: the contents of the file.
/// - `control`: control register 0.
fn check(data: &str, control: u64) {
    let mut machine = Machine::<ZArch>::with_storage(&FeatureSet::default(), 0x8_0000);
    machine.cpu.set_control_register(Register::new(0), control);
    let mut failures = Vec::new();
    for line in data.lines().filter(|line| !line.starts_with('#')) {
        let (before, after) = line.split_once(" -> ").unwrap();
        let mut items = before.split(' ').skip(1);
        let instruction = hex(items.next().unwrap());
        let before = State::parse(items);
        let wanted = State::parse(after.split(' '));

        // Examine all registers, and the 512 bytes that contain the operand. The vector
        // registers contain the floating-point registers.
        let mut area: Vec<_> = (0..16).map(Place::Register).chain([Place::FloatControl]).collect();
        if control & Cr0::VECTOR != 0 {
            area.extend((0..32).map(Place::Vector));
        } else {
            area.extend((0..16).map(Place::Float));
        }
        if let Some(address) = before.values.keys().chain(wanted.values.keys()).find_map(|place| {
            if let Place::Storage(address) = place { Some(address & !0x1FF) } else { None }
        }) {
            area.extend((0..64).map(|index| Place::Storage(address + 8 * index)));
        }
        let actual = execute(&mut machine, &instruction, &before, &area);
        if actual != wanted {
            failures.push(format!("{line}\n  got {actual:X?}"));
        }
        write(&mut machine, area.iter().map(|&place| (place, 0)));
    }
    assert!(failures.is_empty(), "{} are different:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn integer_instructions_agree_with_hyperion() {
    check(include_str!("data/integer.txt"), 0);
}

#[test]
fn character_instructions_agree_with_hyperion() {
    check(include_str!("data/characters.txt"), 0);
}

#[test]
fn decimal_instructions_agree_with_hyperion() {
    check(include_str!("data/decimal.txt"), 0);
}

#[test]
fn hexadecimal_float_instructions_agree_with_hyperion() {
    check(include_str!("data/hexadecimal_float.txt"), Cr0::ALL_FLOAT_REGISTERS);
}

#[test]
fn binary_float_instructions_agree_with_hyperion() {
    check(include_str!("data/binary_float.txt"), Cr0::ALL_FLOAT_REGISTERS);
}

#[test]
fn locked_operations_agree_with_hyperion() {
    check(include_str!("data/locked.txt"), 0);
}

#[test]
fn sort_instructions_agree_with_hyperion() {
    check(include_str!("data/sort.txt"), 0);
}

#[test]
fn decimal_float_instructions_agree_with_hyperion() {
    check(include_str!("data/decimal_float.txt"), Cr0::ALL_FLOAT_REGISTERS);
}

#[test]
fn decimal_float_instructions_agree_with_exact_calculations() {
    check(include_str!("data/decimal_rules.txt"), Cr0::ALL_FLOAT_REGISTERS);
}

#[test]
fn conversions_between_bases_agree_with_exact_calculations() {
    check(include_str!("data/float_operation.txt"), Cr0::ALL_FLOAT_REGISTERS);
}

#[test]
fn vector_instructions_agree_with_hyperion() {
    check(include_str!("data/vector.txt"), Cr0::ALL_FLOAT_REGISTERS | Cr0::VECTOR);
}

#[test]
fn vector_float_instructions_agree_with_hyperion() {
    check(include_str!("data/vector_float.txt"), Cr0::ALL_FLOAT_REGISTERS | Cr0::VECTOR);
}

#[test]
fn vector_decimal_instructions_agree_with_hyperion() {
    check(include_str!("data/vector_decimal.txt"), Cr0::ALL_FLOAT_REGISTERS | Cr0::VECTOR);
}
