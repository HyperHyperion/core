// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that calculate with binary numbers.

use std::cmp::Ordering;

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::float::binary::{self, BinaryFloat, Calculation, Kind, Number};
use crate::float::{FloatException, FloatOperands, Rounding, ThreeFloatOperands, read_checked};
use crate::format::{Rre, Rx};
use crate::instruction_set::Handler;
use crate::program::Trap;

/// Reads the two operands of an instruction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
#[inline(always)]
fn operands<A: Arch, F: FloatOperands, S: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<[S; 2], Trap> {
    cpu.require_binary_float()?;
    Ok([read_checked(cpu, op.first())?, op.second(cpu)?])
}

/// `AEBR`, `AEB`, `SEBR` and others: adds or subtracts, and sets the condition code.
///
/// - `S`: the size of the numbers.
/// - `C`: the calculation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn add<A: Arch, F: FloatOperands, S: BinaryFloat, C: Calculation<2>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let numbers = operands::<A, F, S>(cpu, op)?;
    let (condition, result) = binary::calculate::<A, S, C, 2>(cpu, op.first(), numbers)?;
    cpu.psw.condition = condition;
    result
}

/// `MEEBR`, `MEEB`, `DEBR` and others: multiplies or divides.
///
/// - `S`: the size of the numbers.
/// - `C`: the calculation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_or_divide<A: Arch, F: FloatOperands, S: BinaryFloat, C: Calculation<2>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let numbers = operands::<A, F, S>(cpu, op)?;
    binary::calculate::<A, S, C, 2>(cpu, op.first(), numbers)?.1
}

/// `MDEBR`, `MDEB`, `MXDBR`, `MXDB`: multiplies. The product is exact.
///
/// - `S`: the size of the two factors.
/// - `L`: the size of the product.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_long<A: Arch, F: FloatOperands, S: BinaryFloat, L: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let [first, second] = operands::<A, F, S>(cpu, op)?.map(S::unpack);
    L::require(cpu, op.first())?;
    cpu.write_exact::<L>(op.first(), first.times(second))
}

/// `SQEBR`, `SQEB`, `SQDBR`, `SQDB`, `SQXBR`: calculates the square root.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn square_root<A: Arch, F: FloatOperands, S: BinaryFloat>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let [_, number] = operands::<A, F, S>(cpu, op)?;
    binary::calculate::<A, S, binary::SquareRoot, 1>(cpu, op.first(), [number])?.1
}

/// `MAEBR`, `MAEB`, `MSEBR` and others: multiplies the second and the third operand, and
/// then adds or subtracts the first operand.
///
/// - `S`: the size of the numbers.
/// - `C`: the calculation.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_and_add<A: Arch, F: ThreeFloatOperands, S: BinaryFloat, C: Calculation<3>>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let [first, second] = operands::<A, F, S>(cpu, op)?;
    let third = S::read(cpu, op.third());
    binary::calculate::<A, S, C, 3>(cpu, op.first(), [first, second, third])?.1
}

/// `CEBR`, `CEB`, `KEBR` and others: compares. The condition code is 3 if an operand is not a
/// number.
///
/// - `S`: the size of the numbers.
/// - `SIGNAL`: true if a quiet NaN also causes an exception.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare<A: Arch, F: FloatOperands, S: BinaryFloat, const SIGNAL: bool>(
    cpu: &mut Cpu<A>,
    op: F,
) -> Result<(), Trap> {
    let [first, second] = operands::<A, F, S>(cpu, op)?.map(S::unpack);
    cpu.psw.condition = match binary::compare(first, second) {
        Some(Ordering::Equal) => 0,
        Some(Ordering::Less) => 1,
        Some(Ordering::Greater) => 2,
        None => {
            if SIGNAL || first.is_signaling() || second.is_signaling() {
                cpu.float_control.signal(FloatException::Invalid)?;
            }
            3
        }
    };
    Ok(())
}

/// `LTEBR`, `LTDBR`, `LTXBR`: copies a number, and sets the condition code.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn load_and_test<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let [_, number] = operands::<A, Rre, S>(cpu, op)?.map(S::unpack);
    cpu.write_exact::<S>(op.r1, number)?;
    cpu.psw.condition = number.condition();
    Ok(())
}

/// Makes a handler for `LPEBR`, `LNEBR`, `LCEBR` and others. It copies a number, selects the
/// sign, and sets the condition code. A signaling NaN does not cause an exception.
///
/// - `S`: the size of the number.
/// - `sign`: calculates the new sign from the sign. True is a minus sign.
pub fn change_sign<A: Arch, S: BinaryFloat>(
    sign: impl Fn(bool) -> bool + Copy + 'static,
) -> impl Handler<A, Rre> {
    move |cpu: &mut Cpu<A>, op: Rre| {
        let [_, number] = operands::<A, Rre, S>(cpu, op)?.map(S::unpack);
        let result = Number { negative: sign(number.negative), ..number };
        S::pack(result).write(cpu, op.r1);
        cpu.psw.condition = result.condition();
        Ok(())
    }
}

/// `TCEB`, `TCDB`, `TCXB`: examines the class and the sign of a number. The bits of the
/// second-operand address select the classes that give the condition code 1.
///
/// - `S`: the size of the number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn test_class<A: Arch, S: BinaryFloat>(cpu: &mut Cpu<A>, op: Rx) -> Result<(), Trap> {
    cpu.require_binary_float()?;
    let number = read_checked::<A, S>(cpu, op.r1)?.unpack();
    let class = match number.kind {
        Kind::Zero => 0,
        Kind::Finite if number.exponent >= S::MIN_EXPONENT => 1,
        Kind::Finite => 2,
        Kind::Nan if number.is_signaling() => 5,
        Kind::Nan => 4,
        _ => 3,
    };
    // Each class has one bit for the plus sign, and then one bit for the minus sign.
    let bit = 0x800 >> (2 * class + u32::from(number.negative));
    cpu.psw.condition = u8::from(cpu.address(op.a2) & bit != 0);
    Ok(())
}

impl<A: Arch> Cpu<A> {
    /// Writes a number that fits in a register without rounding. A signaling NaN causes an
    /// exception.
    ///
    /// - `S`: the size of the result.
    /// - `register`: the register.
    /// - `number`: the number.
    #[inline(always)]
    pub(super) fn write_exact<S: BinaryFloat>(
        &mut self,
        register: crate::format::Register,
        number: Number,
    ) -> Result<(), Trap> {
        let result = number.round::<S>(&mut self.float_control, Rounding::TowardZero.into(), 0)?;
        S::pack(result.number).write(self, register);
        Ok(())
    }
}
