// SPDX-License-Identifier: QPL-1.0

//! Functions that run one vector instruction.

use hh_cpu::float::FloatControl;
use hh_cpu::format::{Register, VectorRegister};
use hh_cpu::vector::Vector;
use hh_cpu::{Cr0, FeatureSet, ProgramCode, ZArch};
use hh_processor::Processor;

use super::{Machine, START, running_psw};

/// The place of the data-exception code and of the vector-exception code.
pub const DATA_CODE: u64 = 0x93;
/// The bits in control register 0 that permit the vector registers.
pub const ON: u64 = Cr0::VECTOR | Cr0::ALL_FLOAT_REGISTERS;
/// The size of main storage.
pub const STORAGE: u64 = 0x1_0000;

/// Runs one instruction. General register 2 contains 0x5000.
///
/// - `instruction`: the instruction, as hexadecimal digits.
/// - `off`: the features that are off.
/// - `control`: control register 0.
/// - `registers`: the numbers and the contents of the vector registers.
/// - returns: the machine, and the program interruption code or zero.
pub fn run(
    instruction: &str,
    off: &[&str],
    control: u64,
    registers: &[(u8, u128)],
) -> (Machine<ZArch>, u16) {
    run_float(instruction, off, control, 0, registers)
}

/// Does the work of [`run`], and sets the floating-point-control register.
///
/// - `float_control`: the floating-point-control register.
pub fn run_float(
    instruction: &str,
    off: &[&str],
    control: u64,
    float_control: u32,
    registers: &[(u8, u128)],
) -> (Machine<ZArch>, u16) {
    let mut machine = prepare(instruction, off, control);
    machine.cpu.float_control = FloatControl(float_control);
    for &(number, value) in registers {
        machine.cpu.set_vector(VectorRegister::new(number), Vector::from_bits(value));
    }
    let code = execute(&mut machine);
    (machine, code)
}

/// Makes a machine that is ready to run one instruction. General register 2 contains 0x5000.
///
/// - `instruction`, `off`, `control`: see [`run`].
pub fn prepare(instruction: &str, off: &[&str], control: u64) -> Machine<ZArch> {
    let mut features = FeatureSet::default();
    for name in off {
        features.set(name, false).unwrap();
    }
    let mut machine = Machine::<ZArch>::with_storage(&features, STORAGE);
    machine.write_hex(START, instruction);
    machine.write(0x1A0, &running_psw::<ZArch>(START));
    machine.cpu.set_register(Register::new(2), 0x5000_u64);
    machine.cpu.set_control_register(Register::new(0), control);
    machine
}

/// Runs the instruction. Returns the program interruption code or zero.
///
/// - `machine`: the machine that [`prepare`] returned.
pub fn execute(machine: &mut Machine<ZArch>) -> u16 {
    machine.cpu.restart();
    machine.cpu.run(1);
    machine.take_codes().first().copied().unwrap_or(0)
}

/// Runs one instruction with the vector registers on, and returns vector register 1.
///
/// - `instruction`, `registers`: see [`run`].
pub fn result(instruction: &str, registers: &[(u8, u128)]) -> u128 {
    let (machine, code) = run(instruction, &[], ON, registers);
    assert_eq!(code, 0, "{instruction}");
    machine.cpu.vector(VectorRegister::new(1)).bits()
}

/// Runs one floating-point instruction. Returns vector register 1, the
/// floating-point-control register, and the vector-exception code or zero.
///
/// - `instruction`, `registers`: see [`run`].
/// - `control`: the floating-point-control register.
pub fn float_result(instruction: &str, control: u32, registers: &[(u8, u128)]) -> (u128, u32, u8) {
    let (machine, code) = run_float(instruction, &[], ON, control, registers);
    assert!(code == 0 || code == ProgramCode::VECTOR_PROCESSING.0, "{instruction}");
    let exception = if code == 0 { 0 } else { machine.read(DATA_CODE, 1)[0] };
    let result = machine.cpu.vector(VectorRegister::new(1)).bits();
    (result, machine.cpu.float_control.0, exception)
}
