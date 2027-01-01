// SPDX-License-Identifier: QPL-1.0
// ZVECTOR3.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Copyright (c) 2001-2009 Willem Konynenberg <wfk@xos.nl>
// Translated to Rust from zvector3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that calculate with the numbers in vectors.

use super::{C, Sources, VectorFloat, is_single, set_elements};
use crate::float::binary::Calculation;
use crate::format::{VectorRegister, VrrA, VrrE};
use crate::program::Trap;
use crate::vector::{Vector, require, with_element};

/// Calculates each element, and writes the vector to a register.
///
/// - `E`: the type of the elements.
/// - `K`: the calculation.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register of the result.
/// - `single`: true to calculate only element 0.
/// - `sources`: the operands.
#[inline(always)]
pub fn calculate<E: VectorFloat, K: Calculation<N>, const N: usize>(
    cpu: &mut C,
    register: VectorRegister,
    single: bool,
    sources: [Vector; N],
) -> Result<(), Trap> {
    calculate_signed::<E, K, N, false>(cpu, register, single, sources)
}

/// Does the work of [`calculate`], and can change the sign of the result.
///
/// - `NEGATIVE`: true to change the sign after the calculation. A NaN keeps its sign.
#[inline(always)]
fn calculate_signed<E: VectorFloat, K: Calculation<N>, const N: usize, const NEGATIVE: bool>(
    cpu: &mut C,
    register: VectorRegister,
    single: bool,
    sources: [Vector; N],
) -> Result<(), Trap> {
    if E::HAS_HOST && cpu.float_control.permits_host_arithmetic() {
        let old = cpu.vector(register);
        let result = if single { first_on_host::<E, K, N> } else { all_on_host::<E, K, N> };
        if let Some(result) = result(old, sources) {
            let sign = if NEGATIVE { E::sign_bit() } else { E::default() };
            cpu.set_vector(
                register,
                if single {
                    result.with_element(0, result.element::<E>(0) ^ sign)
                } else {
                    result.map(|element: E| element ^ sign)
                },
            );
            return Ok(());
        }
    }
    calculate_exactly::<E, K, N, NEGATIVE>(cpu, register, single, sources)
}

/// Calculates element 0 on the host CPU. Returns `None` if the result is possibly not correct.
///
/// - `old`: the vector that gives the other elements.
/// - `sources`: the operands.
#[inline(always)]
fn first_on_host<E: VectorFloat, K: Calculation<N>, const N: usize>(
    old: Vector,
    sources: [Vector; N],
) -> Option<Vector> {
    let (result, is_correct) = E::on_host::<K, N>(sources.map(|source| source.element(0)));
    is_correct.then(|| old.with_element(0, result))
}

/// Calculates all elements on the host CPU. Returns `None` if the result is possibly not
/// correct. The compiler makes vector instructions of the host from this loop.
///
/// - `sources`: the operands.
#[inline(always)]
fn all_on_host<E: VectorFloat, K: Calculation<N>, const N: usize>(
    _old: Vector,
    sources: [Vector; N],
) -> Option<Vector> {
    let sources = sources.map(E::split);
    let mut result = E::split(Vector::default());
    let mut is_correct = true;
    for (index, element) in result.as_mut().iter_mut().enumerate() {
        let operands = sources.each_ref().map(|source| source.as_ref()[index]);
        let (value, is_normal) = E::on_host::<K, N>(operands);
        *element = value;
        is_correct &= is_normal;
    }
    is_correct.then(|| E::join(result))
}

/// Does the work of [`calculate_signed`] without the host CPU.
#[inline(never)]
fn calculate_exactly<E: VectorFloat, K: Calculation<N>, const N: usize, const NEGATIVE: bool>(
    cpu: &mut C,
    register: VectorRegister,
    single: bool,
    sources: [Vector; N],
) -> Result<(), Trap> {
    let rounding = cpu.float_control.binary_rounding();
    set_elements::<E>(cpu, register, single, 1, |control, index| {
        let numbers = sources.map(|source| E::number(source, index));
        let exact = K::exact::<E>(numbers, rounding);
        let result = exact.round::<E>(control, rounding.into(), 0)?;
        result.end()?;
        Ok(E::pack(if NEGATIVE { -result.number } else { result.number }))
    })
}

/// `VFMA`, `VFMS`, `VFNMA`, `VFNMS`: multiplies the second and the third operand, and then adds
/// or subtracts the fourth operand.
///
/// - `K`: the calculation.
/// - `NEGATIVE`: true to change the sign of the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn multiply_and_add<K: Calculation<3>, const NEGATIVE: bool>(
    cpu: &mut C,
    op: VrrE,
) -> Result<(), Trap> {
    let single = is_single(op.m5.number())?;
    let [a, b, c] = op.sources(cpu);
    with_element!(cpu, op.m6.number(), [u64; 135: u32 u128], E => {
        calculate_signed::<E, K, 3, NEGATIVE>(cpu, op.v1, single, [c, a, b])
    })
}

/// `VFPSO`: changes the sign of each number. A NaN does not cause an exception.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m5` is 0 for the opposite sign, 1 for a minus sign, and 2 for a plus
///   sign.
pub fn change_sign(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    let single = is_single(op.m4.number())?;
    require(op.m5.number() <= 2)?;
    let source = cpu.vector(op.v2);
    let result = with_element!(cpu, op.m3.number(), [u64; 135: u32 u128], E => {
        let sign = <E as VectorFloat>::sign_bit();
        let result = match op.m5.number() {
            0 => source.map(|element: E| element ^ sign),
            1 => source.map(|element: E| element | sign),
            _ => source.map(|element: E| element & !sign),
        };
        if single { cpu.vector(op.v1).with_element(0, result.element::<E>(0)) } else { result }
    });
    cpu.set_vector(op.v1, result);
    Ok(())
}
