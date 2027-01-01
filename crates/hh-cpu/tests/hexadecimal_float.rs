// SPDX-License-Identifier: QPL-1.0

//! Tests of the hexadecimal floating-point instructions. `hyperion.rs` contains more
//! operands.

mod support;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Cr0, Esa390, FeatureSet, ProgramCode, Psw, S370, ZArch};
use hh_processor::Processor;
use support::{Machine, START, running_psw};

/// The place of the data-exception code.
const DATA_EXCEPTION_CODE: u64 = 0x93;
/// One, as a long number.
const ONE: u64 = 0x4110_0000_0000_0000;
/// The bit that permits all floating-point registers.
const ALL: u64 = Cr0::ALL_FLOAT_REGISTERS;

/// Runs one instruction.
///
/// - `instruction`: the instruction, as hexadecimal digits. Register 2 contains 5000.
/// - `control`: control register 0.
/// - `mask`: the program mask.
/// - `registers`: the numbers and the contents of the floating-point registers.
/// - returns: the machine, and the program interruption code or zero.
fn run<A: Arch>(
    instruction: &str,
    control: u64,
    mask: u8,
    registers: &[(u8, u64)],
) -> (Machine<A>, u16) {
    let mut machine = Machine::<A>::with_storage(&FeatureSet::default(), 0x1_0000);
    machine.write_hex(START, instruction);
    machine.write(A::RESTART.new, &running_psw::<A>(START));
    machine.cpu.set_register(Register::new(2), 0x5000_u64);
    machine.cpu.set_control_register(Register::new(0), control);
    for &(number, value) in registers {
        machine.cpu.set_float_register(Register::new(number), value);
    }
    machine.cpu.restart();
    machine.cpu.psw.program_mask = mask;
    machine.cpu.run(1);
    let code = machine.take_codes().first().copied().unwrap_or(0);
    (machine, code)
}

/// Runs one instruction of z/Architecture, and examines registers.
///
/// - `instruction`, `registers`: see [`run`].
/// - `wanted`: the contents of floating-point registers after the instruction.
fn check(instruction: &str, registers: &[(u8, u64)], wanted: &[(u8, u64)]) {
    let (machine, code) = run::<ZArch>(instruction, ALL, 0, registers);
    assert_eq!(code, 0, "{instruction}");
    for &(number, value) in wanted {
        let actual = machine.cpu.float_register(Register::new(number));
        assert_eq!(actual, value, "{instruction}: register {number} is {actual:016X}");
    }
}

#[test]
fn arithmetic_is_correct_in_all_architectures() {
    /// Adds, subtracts, multiplies and divides 1 and 3.
    fn examine<A: Arch>() {
        let three = ONE * 3 - ((0x41 * 2) << 56);
        for (instruction, wanted) in [
            ("2A 02", 0x4140_0000_0000_0000_u64), // ADR 0,2
            ("2B 02", 0xC120_0000_0000_0000),     // SDR 0,2
            ("2C 02", three),                     // MDR 0,2
            ("2D 02", 0x4055_5555_5555_5555),     // DDR 0,2
            ("3D 02", 0x4055_5555_0000_0000),     // DER 0,2
            ("24 00", 0x4080_0000_0000_0000),     // HDR 0,0
        ] {
            let (machine, code) = run::<A>(instruction, 0, 0, &[(0, ONE), (2, three)]);
            assert_eq!(code, 0);
            assert_eq!(machine.cpu.float_register(Register::new(0)), wanted, "{instruction}");
        }
    }
    examine::<S370>();
    examine::<Esa390>();
    examine::<ZArch>();
}

#[test]
fn control_program_permits_registers() {
    // LDR 1,0 and LDR 0,1
    for instruction in ["28 10", "28 01"] {
        assert_eq!(run::<ZArch>(instruction, ALL, 0, &[]).1, 0);
        assert_eq!(run::<S370>(instruction, ALL, 0, &[]).1, ProgramCode::SPECIFICATION.0);
        let (machine, code) = run::<ZArch>(instruction, 0, 0, &[]);
        assert_eq!(code, ProgramCode::DATA.0);
        assert_eq!(machine.read(DATA_EXCEPTION_CODE, 1), [1]);
    }
    // AXR 2,0 and AXR 0,6: registers 2 and 6 are not the first registers of a pair.
    for instruction in ["36 20", "36 06"] {
        assert_eq!(run::<ZArch>(instruction, ALL, 0, &[]).1, ProgramCode::SPECIFICATION.0);
    }
    // LD 8,0(2): the CPU does not fetch the operand.
    assert_eq!(run::<Esa390>("6880 2000", 0, 0, &[]).1, ProgramCode::DATA.0);
}

#[test]
fn program_mask_selects_exceptions() {
    let small = 0x0110_0000_0000_0000;
    let register = |machine: &Machine<ZArch>| machine.cpu.float_register(Register::new(0));
    // MDR 0,2: the characteristic is too small.
    let registers = [(0, small), (2, small)];
    let (machine, code) = run::<ZArch>("2C 02", ALL, 0, &registers);
    assert_eq!((register(&machine), code), (0, 0));
    let (machine, code) = run::<ZArch>("2C 02", ALL, Psw::EXPONENT_UNDERFLOW, &registers);
    assert_eq!(code, ProgramCode::EXPONENT_UNDERFLOW.0);
    assert_eq!(register(&machine), 0x4110_0000_0000_0000);

    // SDR 0,0: the characteristic stays if the significance mask is on.
    let (machine, code) = run::<ZArch>("2B 00", ALL, 0, &[(0, ONE)]);
    assert_eq!((register(&machine), code), (0, 0));
    let (machine, code) = run::<ZArch>("2B 00", ALL, Psw::SIGNIFICANCE, &[(0, ONE)]);
    assert_eq!((register(&machine), code), (0x41 << 56, ProgramCode::SIGNIFICANCE.0));

    // These exceptions do not depend on the mask.
    let large = 0x7FFF_FFFF_FFFF_FFFF;
    let (machine, code) = run::<ZArch>("2A 00", ALL, 0, &[(0, large)]); // ADR 0,0
    assert_eq!(code, ProgramCode::EXPONENT_OVERFLOW.0);
    assert_eq!(register(&machine), 0x001F_FFFF_FFFF_FFFF);
    let (_, code) = run::<ZArch>("2D 02", ALL, 0, &[(0, ONE)]); // DDR 0,2
    assert_eq!(code, ProgramCode::FLOATING_POINT_DIVIDE.0);
    let (_, code) = run::<ZArch>("B244 0000", ALL, 0, &[(0, ONE | 1 << 63)]); // SQDR 0,0
    assert_eq!(code, ProgramCode::SQUARE_ROOT.0);
}

#[test]
fn multiply_and_add_examines_the_characteristic() {
    // MADR 0,2,4: the product is too large, but Hyperion does not cause an exception.
    let large = 0x7F10_0000_0000_0000;
    let (machine, code) = run::<ZArch>("B33E 0024", ALL, 0, &[(2, large), (4, large)]);
    assert_eq!(code, ProgramCode::EXPONENT_OVERFLOW.0);
    assert_eq!(machine.cpu.float_register(Register::new(0)), 0x3D10_0000_0000_0000);
}

#[test]
fn extended_results_use_a_pair() {
    // MXDR 0,4: Hyperion writes the low part to register 1.
    let third = 0x4055_5555_5555_5555;
    let product = [(0, 0x401C_71C7_1C71_C71C), (1, 9), (2, 0x3238_E38E_38E3_8E39)];
    check("27 04", &[(0, third), (1, 9), (4, third)], &product);
    // LDXR 0,4: the first digit of register 6 is 8. Hyperion uses an incorrect bit.
    check("25 04", &[(4, ONE), (6, 0x3380_0000_0000_0000)], &[(0, ONE + 1)]);
    check("25 04", &[(4, ONE), (6, 0x337F_FFFF_FFFF_FFFF)], &[(0, ONE)]);
    // LXER 0,4: Hyperion writes an incorrect characteristic to register 2.
    check("B326 0004", &[(4, ONE)], &[(0, ONE), (2, 0x33 << 56)]);
    // LXR 1,4
    check("B365 0014", &[(4, 7), (6, 8)], &[(1, 7), (3, 8)]);
}

#[test]
fn square_root_rounds() {
    // SQDR 0,2; SQER 0,2; SQXR 0,4
    let (two, four) = (0x4120_0000_0000_0000, 0x4140_0000_0000_0000);
    check("B244 0002", &[(2, four)], &[(0, 0x4120_0000_0000_0000)]);
    check("B244 0002", &[(2, two)], &[(0, 0x4116_A09E_667F_3BCD)]);
    check("B245 0002", &[(2, two)], &[(0, 0x4116_A09E_0000_0000)]);
    check("B336 0004", &[(4, two)], &[(0, 0x4116_A09E_667F_3BCC), (2, 0x3390_8B2F_B136_6EA9)]);
}

#[test]
fn unnormalized_sum_is_exact() {
    let minus = 1 << 63;
    // MAYR 0,4,6: a small addend with a different sign removes one from the last digit.
    let product = [(4, 0x4E00_0000_0000_0001), (6, 0x4E00_0000_0000_0001)];
    let small = minus | 0x3010_0000_0000_0000;
    check("B33A 0046", &[(0, small), product[0], product[1]], &[(0, 0x5C << 56), (2, 0x4E << 56)]);
    // Without a product, the sum has no digits, but it has the sign of the addend.
    check("B33A 0046", &[(0, small)], &[(0, minus | 0x40 << 56), (2, minus | 0x32 << 56)]);
}

#[test]
fn conversion_to_an_integer_rounds() {
    let register = Register::new(1);
    let half = 0x4080_0000_0000_0000;
    let two_and_a_half = 0x4128_0000_0000_0000;
    for (mask, first, second) in [(0, 0, 2), (1, 1, 3), (4, 0, 2), (5, 0, 2), (6, 1, 3), (7, 0, 2)]
    {
        // CGDR 1,mask,0
        let instruction = format!("B3C9 {mask}010");
        for (number, wanted) in [(half, first), (two_and_a_half, second)] {
            let (machine, _) = run::<ZArch>(&instruction, ALL, 0, &[(0, number)]);
            assert_eq!(machine.cpu.register::<u64>(register), wanted, "{instruction}");
            assert_eq!(machine.cpu.psw.condition, 2);
        }
    }
    assert_eq!(run::<ZArch>("B3C9 2010", ALL, 0, &[]).1, ProgramCode::SPECIFICATION.0);
    // CFDR 1,0,0: the number is too small.
    let number = 0xC900_0000_0000_0000 | 0xFF_FFFF_FFFF_FFFF;
    let (machine, _) = run::<ZArch>("B3B9 0010", ALL, 0, &[(0, number)]);
    assert_eq!(machine.cpu.register::<u32>(register), 0x8000_0000);
    assert_eq!(machine.cpu.psw.condition, 3);
}
