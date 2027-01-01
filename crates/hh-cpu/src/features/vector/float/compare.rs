// SPDX-License-Identifier: QPL-1.0
// ZVECTOR3.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Copyright (c) 2001-2009 Willem Konynenberg <wfk@xos.nl>
// Translated to Rust from zvector3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that compare or examine the numbers in vectors.

use std::cmp::Ordering;

use super::{C, SINGLE, VectorFloat, at_element, condition, is_single};
use crate::arch::ZArch;
use crate::float::binary;
use crate::format::{VriE, VrrA, VrrC};
use crate::instruction_set::Handler;
use crate::program::Trap;
use crate::vector::{Element, require, with_element};

/// Makes a handler for `VFCE`, `VFCH` and `VFCHE`. It compares each pair of numbers, and an
/// element of the result has only ones if the condition is true.
///
/// - `is_true`: returns true if the order of the two numbers is the condition.
pub fn compare_all(
    is_true: impl Fn(Ordering) -> bool + Copy + 'static,
) -> impl Handler<ZArch, VrrC> {
    /// The bit in `m5` for an exception if a number is a quiet NaN.
    const SIGNAL: u8 = 4;
    move |cpu: &mut C, op: VrrC| {
        let (mask, sets_condition) = (op.m5.number(), op.m6.number());
        require(mask & !(SINGLE | SIGNAL) == 0 && sets_condition <= 1)?;
        let single = mask & SINGLE != 0;
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        with_element!(cpu, op.m4.number(), [u64; 135: u32 u128], E => {
            super::set_elements::<E>(cpu, op.v1, single, 1, |control, index| {
                let numbers = [a, b].map(|vector| vector.element::<E>(index));
                let order = binary::compare_and_signal(control, numbers, mask & SIGNAL != 0)?;
                Ok(E::mask(order.is_some_and(is_true)))
            })?;
            if sets_condition != 0 {
                cpu.psw.condition = condition::<E>(cpu.vector(op.v1), single);
            }
            Ok(())
        })
    }
}

/// `WFC`, `WFK`: compares element 0 of two vectors, and sets the condition code.
///
/// - `SIGNAL`: true if a quiet NaN also causes an exception.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn compare_first<const SIGNAL: bool>(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    require(op.m4.number() == 0)?;
    let vectors = [cpu.vector(op.v1), cpu.vector(op.v2)];
    let order = with_element!(cpu, op.m3.number(), [u64; 135: u32 u128], E => {
        let numbers = vectors.map(|vector| vector.element::<E>(0));
        binary::compare_and_signal(&mut cpu.float_control, numbers, SIGNAL)
    });
    let order = order.map_err(|trap| at_element(trap, 0))?;
    cpu.psw.condition = binary::condition_of(order);
    Ok(())
}

/// `VFTCI`: examines the class and the sign of each number. The bits of the immediate operand
/// select the classes for which the element of the result has only ones.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
pub fn test_class(cpu: &mut C, op: VriE) -> Result<(), Trap> {
    let single = is_single(op.m5.number())?;
    let source = cpu.vector(op.v2);
    with_element!(cpu, op.m4.number(), [u64; 135: u32 u128], E => {
        super::set_elements::<E>(cpu, op.v1, single, 1, |_, index| {
            let class = E::number(source, index).class_bit::<E>();
            Ok(E::mask(class & op.i3 != 0))
        })?;
        cpu.psw.condition = condition::<E>(cpu.vector(op.v1), single);
        Ok(())
    })
}
