// SPDX-License-Identifier: QPL-1.0
// ZVECTOR3.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Copyright (c) 2001-2009 Willem Konynenberg <wfk@xos.nl>
// Translated to Rust from zvector3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Handlers that select the smaller or the larger number.

use std::cmp::Ordering;

use super::{C, VectorFloat, is_single, set_elements};
use crate::float::binary::{BinaryFloat, Number};
use crate::float::{FloatControl, FloatException};
use crate::format::VrrC;
use crate::program::{ProgramCode, Trap};
use crate::vector::with_element;

/// The function of a programming language that the instruction simulates. The functions are
/// different if a number is a NaN, or if the numbers are zeros with different signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    /// `maxNum` of the IEEE standard. A quiet NaN is a missing number.
    Ieee,
    /// `Math.max` of Java. The result is a NaN if a number is a NaN.
    Java,
    /// The C macro `a > b ? a : b`.
    Macro,
    /// `std::max` of C++, which is `a < b ? b : a`.
    Algorithm,
    /// `fmax` of C.
    Library,
}

impl Method {
    /// Selects one of two numbers.
    ///
    /// - `E`: the size of the numbers.
    /// - `control`: the floating-point-control register.
    /// - `bits`: the two numbers.
    /// - `order`: the order of the two numbers. `Greater` selects the first number. It is
    ///   `None` if a number is a NaN.
    /// - `is_maximum`: true if the instruction wants the larger number.
    fn select<E: VectorFloat>(
        self,
        control: &mut FloatControl,
        bits: [E; 2],
        order: Option<Ordering>,
        is_maximum: bool,
    ) -> Result<E, Trap> {
        let [a, b] = bits;
        let Some(order) = order else {
            return self.select_nan(control, bits);
        };
        let selects_first = match (order, self) {
            (Ordering::Greater, _) => true,
            (Ordering::Less, _) => false,
            (_, Self::Macro) => false,
            (_, Self::Algorithm) => true,
            // Plus zero is larger than minus zero.
            _ => (a & E::sign_bit() == E::default()) == is_maximum,
        };
        Ok(if selects_first { a } else { b })
    }

    /// Does the work of [`select`](Self::select) if a number is a NaN.
    fn select_nan<E: VectorFloat>(
        self,
        control: &mut FloatControl,
        bits: [E; 2],
    ) -> Result<E, Trap> {
        let [a, b] = bits;
        let numbers = bits.map(E::unpack);
        let [is_first_nan, is_second_nan] = numbers.map(Number::is_nan);
        let is_signaling = numbers.iter().any(|number| number.is_signaling());
        // The number, or the first NaN if both are NaNs.
        let number = if is_first_nan && !is_second_nan { b } else { a };
        match self {
            Self::Ieee if !is_signaling => Ok(number),
            Self::Ieee | Self::Java => {
                let nan = Number::select_nan(numbers).unwrap_or(Number::INVALID);
                nan.pack_exact(control)
            }
            Self::Library if !is_signaling => Ok(number),
            _ => {
                control.signal(FloatException::Invalid)?;
                Ok(match self {
                    Self::Macro => b,
                    Self::Algorithm => a,
                    _ => number,
                })
            }
        }
    }
}

/// `VFMAX`, `VFMIN`: selects the larger or the smaller number of each pair.
///
/// - `MAXIMUM`: true for the larger number.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `m6` selects the [`Method`]. Its high bit is one to compare the
///   numbers without their signs. Then the result has a plus sign, but not with the method of
///   the IEEE standard.
pub fn select<const MAXIMUM: bool>(cpu: &mut C, op: VrrC) -> Result<(), Trap> {
    let single = is_single(op.m5.number())?;
    let mask = op.m6.number();
    let method = match mask & 7 {
        0 => Method::Ieee,
        1 => Method::Java,
        2 => Method::Macro,
        3 => Method::Algorithm,
        4 => Method::Library,
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    };
    let ignores_signs = mask & 8 != 0;
    let removes_signs = ignores_signs && method != Method::Ieee;

    let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    with_element!(cpu, op.m4.number(), [u64 u32 u128], E => {
        let kept = if removes_signs { !E::sign_bit() } else { !0 };
        set_elements::<E>(cpu, op.v1, single, 1, |control, index| {
            let bits = [a, b].map(|vector| vector.element::<E>(index) & kept);
            let order = if ignores_signs {
                let [a, b] = bits.map(|number| number & !E::sign_bit());
                // Numbers that differ only in their signs need one more comparison.
                a.order(b).map(|order| order.then_with(|| compare_signs(bits)))
            } else {
                bits[0].order(bits[1])
            };
            let order = if MAXIMUM { order } else { order.map(Ordering::reverse) };
            method.select(control, bits, order, MAXIMUM)
        })
    })
}

/// Compares the signs of two numbers. A number with a plus sign is larger.
///
/// - `E`: the size of the numbers.
/// - `numbers`: the bits of the numbers.
fn compare_signs<E: VectorFloat>(numbers: [E; 2]) -> Ordering {
    let [a, b] = numbers.map(|number| number & E::sign_bit());
    b.cmp(&a)
}
