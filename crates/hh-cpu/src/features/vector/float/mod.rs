// SPDX-License-Identifier: QPL-1.0
// ZVECTOR3.C   (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Copyright (c) 2001-2009 Willem Konynenberg <wfk@xos.nl>
// Translated to Rust from zvector3.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Vector instructions for binary (IEEE) floating-point numbers.
//!
//! An element has the same result as the instruction for one number. But if an IEEE exception
//! causes a program interruption, the instruction changes no element and no flag.
//!
//! See [`binary`](crate::float::binary) for the arithmetic.

mod arithmetic;
mod compare;
mod convert;
mod select;

use super::{C, Sources};
use crate::float::FloatControl;
use crate::float::binary::{
    BinaryFloat, Difference, DifferenceOfProduct, Number, Product, Quotient, SquareRoot, Sum,
    SumOfProduct,
};
use crate::format::{VectorRegister, VrrA, VrrC};
use crate::program::{ProgramCode, Trap};
use crate::vector::{Element, Vector, VectorInstaller, require, with_element};

/// The bit in a mask that selects only element 0.
const SINGLE: u8 = 8;

/// An element that contains a floating-point number.
trait VectorFloat: BinaryFloat + Element {
    /// The bit of the sign.
    fn sign_bit() -> Self {
        Self::flag(true) << (<Self as Element>::BITS - 1)
    }

    /// Reads the number in an element.
    ///
    /// - `vector`: the vector.
    /// - `index`: the number of the element.
    #[inline(always)]
    fn number(vector: Vector, index: usize) -> Number {
        vector.element::<Self>(index).unpack()
    }
}

impl<E: BinaryFloat + Element> VectorFloat for E {}

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    /// Adds instructions that calculate. `m` is the mask that selects the elements.
    macro_rules! calculation {
        ($($code:literal $mnemonic:literal $format:ident.$size:ident, $mask:ident,
            $calculation:ident;)*
        ) => {$(
            set.add($code, $mnemonic, |cpu: &mut C, op: $format| {
                let single = is_single(op.$mask.number())?;
                let sources = op.sources(cpu);
                with_element!(cpu, op.$size.number(), [u64; 135: u32 u128], E => {
                    arithmetic::calculate::<E, $calculation, _>(cpu, op.v1, single, sources)
                })
            });
        )*};
    }
    calculation! {
        0xE7E2 "VFS" VrrC.m4, m5, Difference;
        0xE7E3 "VFA" VrrC.m4, m5, Sum;
        0xE7E5 "VFD" VrrC.m4, m5, Quotient;
        0xE7E7 "VFM" VrrC.m4, m5, Product;
        0xE7CE "VFSQ" VrrA.m3, m4, SquareRoot;
    }
    set.add(0xE78E, "VFMS", arithmetic::multiply_and_add::<DifferenceOfProduct, false>);
    set.add(0xE78F, "VFMA", arithmetic::multiply_and_add::<SumOfProduct, false>);

    set.add(0xE7E8, "VFCE", compare::compare_all(|order| order.is_eq()));
    set.add(0xE7EA, "VFCHE", compare::compare_all(|order| order.is_ge()));
    set.add(0xE7EB, "VFCH", compare::compare_all(|order| order.is_gt()));
    set.add(0xE7CB, "WFC", compare::compare_first::<false>);
    set.add(0xE7CA, "WFK", compare::compare_first::<true>);
    set.add(0xE74A, "VFTCI", compare::test_class);

    set.add(0xE7C0, "VCLGD", convert::to_integer::<false>);
    set.add(0xE7C1, "VCDLG", convert::from_integer::<false>);
    set.add(0xE7C2, "VCGD", convert::to_integer::<true>);
    set.add(0xE7C3, "VCDG", convert::from_integer::<true>);
    set.add(0xE7C4, "VFLL", convert::lengthen);
    set.add(0xE7C5, "VFLR", convert::round);
    set.add(0xE7C7, "VFI", convert::integer_part);
    set.add(0xE7CC, "VFPSO", arithmetic::change_sign);
}

/// Adds the instructions of the first vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_1(set: &mut VectorInstaller<'_>) {
    set.add(0xE79E, "VFNMS", arithmetic::multiply_and_add::<DifferenceOfProduct, true>);
    set.add(0xE79F, "VFNMA", arithmetic::multiply_and_add::<SumOfProduct, true>);
    set.add(0xE7EE, "VFMIN", select::select::<false>);
    set.add(0xE7EF, "VFMAX", select::select::<true>);
}

/// Examines a mask that contains only the bit for element 0. Returns true if the instruction
/// uses only this element.
///
/// - `mask`: the mask.
#[inline(always)]
fn is_single(mask: u8) -> Result<bool, Trap> {
    require(mask & !SINGLE == 0)?;
    Ok(mask != 0)
}

/// Calculates the elements one after the other, and writes them to a register. If an element
/// causes a program interruption, nothing changes.
///
/// - `E`: the type of the elements in the result.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register of the result.
/// - `single`: true to calculate only element 0. The other elements do not change.
/// - `step`: the difference between the numbers of two elements that the operation uses.
/// - `operation`: calculates the element with this number.
fn set_elements<E: Element>(
    cpu: &mut C,
    register: VectorRegister,
    single: bool,
    step: usize,
    mut operation: impl FnMut(&mut FloatControl, usize) -> Result<E, Trap>,
) -> Result<(), Trap> {
    let mut control = cpu.float_control;
    let mut result = cpu.vector(register);
    for index in 0..if single { 1 } else { E::COUNT } {
        let source = index * step;
        let element = operation(&mut control, source).map_err(|trap| at_element(trap, source))?;
        result = result.with_element(index, element);
    }
    cpu.float_control = control;
    cpu.set_vector(register, result);
    Ok(())
}

/// Changes a data exception into a vector-processing exception.
///
/// - `trap`: the data exception.
/// - `index`: the number of the element.
pub(super) fn at_element(trap: Trap, index: usize) -> Trap {
    debug_assert_eq!(trap.code, ProgramCode::DATA);
    // The left bit that is one shows the IEEE exception. 1 is an invalid operation, and 5 is
    // an inexact result.
    Trap::vector_processing(index, trap.data.leading_zeros() as u8 + 1)
}

/// Returns the vector that [`condition_of_mask`](super::integer::condition_of_mask) examines.
///
/// - `E`: the type of the elements.
/// - `mask`: a vector in which each element is a true or false value.
/// - `single`: true to examine only element 0.
#[inline(always)]
fn condition<E: Element>(mask: Vector, single: bool) -> u8 {
    let examined = if single { Vector::splat(mask.element::<E>(0)) } else { mask };
    super::integer::condition_of_mask(examined)
}
