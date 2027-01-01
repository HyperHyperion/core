// SPDX-License-Identifier: QPL-1.0
// FLOAT.C      (C) Copyright Peter Kuschnerus, 2000-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from float.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The hexadecimal floating-point instructions.
//!
//! See [`hexadecimal`](crate::float::hexadecimal) for the arithmetic.

mod arithmetic;
mod convert;
mod unnormalized;

use crate::arch::{Arch, ZArch};
use crate::feature::Feature;
use crate::format::{Rr, Rrd, Rre, Rx, Rxf};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Six, Two};
use arithmetic::{
    add, change_sign, compare, divide, halve, integer_part, multiply, multiply_and_add,
    square_root, subtract,
};
use convert::{from_integer, lengthen, round, to_integer};
use unnormalized::{multiply_add_unnormalized, multiply_unnormalized};

use super::handlers::{load_float, store_float};

/// The facility for the instructions that multiply and add.
const MULTIPLY_ADD: u16 = 20;
/// The facility for the instructions that do not normalize the product.
const UNNORMALIZED_EXTENSION: u16 = 23;

/// The instructions that all architectures have.
#[derive(Clone, Copy, Debug)]
pub struct HexadecimalFloat;

impl<A: Arch> Feature<A> for HexadecimalFloat {
    fn name(&self) -> &'static str {
        "hexadecimal-float"
    }

    fn install(&self, set: &mut Installer<A>) {
        // Loads and stores.
        set.add(One(0x28), "LDR", load_float::<A, Rr, u64>);
        set.add(One(0x68), "LD", load_float::<A, Rx, u64>);
        set.add(One(0x38), "LER", load_float::<A, Rr, u32>);
        set.add(One(0x78), "LE", load_float::<A, Rx, u32>);
        set.add(One(0x60), "STD", store_float::<A, u64, false>);
        set.add(One(0x70), "STE", store_float::<A, u32, false>);
        set.add(One(0x25), "LDXR", round::<A, Rr, u128, u64>);
        set.add(One(0x35), "LEDR", round::<A, Rr, u64, u32>);

        // Signs.
        set.add(One(0x20), "LPDR", change_sign::<A, Rr, u64>(|_| false));
        set.add(One(0x21), "LNDR", change_sign::<A, Rr, u64>(|_| true));
        set.add(One(0x22), "LTDR", change_sign::<A, Rr, u64>(|negative| negative));
        set.add(One(0x23), "LCDR", change_sign::<A, Rr, u64>(|negative| !negative));
        set.add(One(0x30), "LPER", change_sign::<A, Rr, u32>(|_| false));
        set.add(One(0x31), "LNER", change_sign::<A, Rr, u32>(|_| true));
        set.add(One(0x32), "LTER", change_sign::<A, Rr, u32>(|negative| negative));
        set.add(One(0x33), "LCER", change_sign::<A, Rr, u32>(|negative| !negative));

        // Addition, subtraction and comparison.
        set.add(One(0x3A), "AER", add::<A, Rr, u32, true>);
        set.add(One(0x7A), "AE", add::<A, Rx, u32, true>);
        set.add(One(0x2A), "ADR", add::<A, Rr, u64, true>);
        set.add(One(0x6A), "AD", add::<A, Rx, u64, true>);
        set.add(One(0x36), "AXR", add::<A, Rr, u128, true>);
        set.add(One(0x3E), "AUR", add::<A, Rr, u32, false>);
        set.add(One(0x7E), "AU", add::<A, Rx, u32, false>);
        set.add(One(0x2E), "AWR", add::<A, Rr, u64, false>);
        set.add(One(0x6E), "AW", add::<A, Rx, u64, false>);
        set.add(One(0x3B), "SER", subtract::<A, Rr, u32, true>);
        set.add(One(0x7B), "SE", subtract::<A, Rx, u32, true>);
        set.add(One(0x2B), "SDR", subtract::<A, Rr, u64, true>);
        set.add(One(0x6B), "SD", subtract::<A, Rx, u64, true>);
        set.add(One(0x37), "SXR", subtract::<A, Rr, u128, true>);
        set.add(One(0x3F), "SUR", subtract::<A, Rr, u32, false>);
        set.add(One(0x7F), "SU", subtract::<A, Rx, u32, false>);
        set.add(One(0x2F), "SWR", subtract::<A, Rr, u64, false>);
        set.add(One(0x6F), "SW", subtract::<A, Rx, u64, false>);
        set.add(One(0x39), "CER", compare::<A, Rr, u32>);
        set.add(One(0x79), "CE", compare::<A, Rx, u32>);
        set.add(One(0x29), "CDR", compare::<A, Rr, u64>);
        set.add(One(0x69), "CD", compare::<A, Rx, u64>);

        // Multiplication and division.
        set.add(One(0x3C), "MDER", multiply::<A, Rr, u32, u64>);
        set.add(One(0x7C), "MDE", multiply::<A, Rx, u32, u64>);
        set.add(One(0x2C), "MDR", multiply::<A, Rr, u64, u64>);
        set.add(One(0x6C), "MD", multiply::<A, Rx, u64, u64>);
        set.add(One(0x27), "MXDR", multiply::<A, Rr, u64, u128>);
        set.add(One(0x67), "MXD", multiply::<A, Rx, u64, u128>);
        set.add(One(0x26), "MXR", multiply::<A, Rr, u128, u128>);
        set.add(One(0x3D), "DER", divide::<A, Rr, u32>);
        set.add(One(0x7D), "DE", divide::<A, Rx, u32>);
        set.add(One(0x2D), "DDR", divide::<A, Rr, u64>);
        set.add(One(0x6D), "DD", divide::<A, Rx, u64>);
        set.add(Two(0xB22D), "DXR", divide::<A, Rre, u128>);
        set.add(One(0x34), "HER", halve::<A, u32>);
        set.add(One(0x24), "HDR", halve::<A, u64>);
    }
}

/// The square-root facility.
#[derive(Clone, Copy, Debug)]
pub struct SquareRoot;

impl<A: Arch> Feature<A> for SquareRoot {
    fn name(&self) -> &'static str {
        "square-root"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["hexadecimal-float"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB245), "SQER", square_root::<A, Rre, u32>);
        set.add(Two(0xB244), "SQDR", square_root::<A, Rre, u64>);
    }
}

/// The extensions: instructions for more sizes, and instructions that change a number into
/// an integer.
#[derive(Clone, Copy, Debug)]
pub struct HexadecimalFloatExtensions;

impl<A: Arch> Feature<A> for HexadecimalFloatExtensions {
    fn name(&self) -> &'static str {
        "hexadecimal-float-extensions"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["square-root", "float-support"]
    }

    fn install(&self, set: &mut Installer<A>) {
        // Loads and signs.
        set.add(Two(0xB324), "LDER", lengthen::<A, Rre, u32, u64>);
        set.add(Two(0xB325), "LXDR", lengthen::<A, Rre, u64, u128>);
        set.add(Two(0xB326), "LXER", lengthen::<A, Rre, u32, u128>);
        set.add(Six(0xED, 0x24), "LDE", lengthen::<A, Rx, u32, u64>);
        set.add(Six(0xED, 0x25), "LXD", lengthen::<A, Rx, u64, u128>);
        set.add(Six(0xED, 0x26), "LXE", lengthen::<A, Rx, u32, u128>);
        set.add(Two(0xB366), "LEXR", round::<A, Rre, u128, u32>);
        set.add(Two(0xB360), "LPXR", change_sign::<A, Rre, u128>(|_| false));
        set.add(Two(0xB361), "LNXR", change_sign::<A, Rre, u128>(|_| true));
        set.add(Two(0xB362), "LTXR", change_sign::<A, Rre, u128>(|negative| negative));
        set.add(Two(0xB363), "LCXR", change_sign::<A, Rre, u128>(|negative| !negative));

        // Arithmetic.
        set.add(Two(0xB369), "CXR", compare::<A, Rre, u128>);
        set.add(Two(0xB337), "MEER", multiply::<A, Rre, u32, u32>);
        set.add(Six(0xED, 0x37), "MEE", multiply::<A, Rx, u32, u32>);
        set.add(Two(0xB336), "SQXR", square_root::<A, Rre, u128>);
        set.add(Six(0xED, 0x34), "SQE", square_root::<A, Rx, u32>);
        set.add(Six(0xED, 0x35), "SQD", square_root::<A, Rx, u64>);

        // Integers.
        set.add(Two(0xB377), "FIER", integer_part::<A, u32>);
        set.add(Two(0xB37F), "FIDR", integer_part::<A, u64>);
        set.add(Two(0xB367), "FIXR", integer_part::<A, u128>);
        set.add(Two(0xB3B4), "CEFR", from_integer::<A, i32, u32>);
        set.add(Two(0xB3B5), "CDFR", from_integer::<A, i32, u64>);
        set.add(Two(0xB3B6), "CXFR", from_integer::<A, i32, u128>);
        set.add(Two(0xB3B8), "CFER", to_integer::<A, u32, u32>);
        set.add(Two(0xB3B9), "CFDR", to_integer::<A, u64, u32>);
        set.add(Two(0xB3BA), "CFXR", to_integer::<A, u128, u32>);
    }
}

/// The instructions that convert 64-bit integers.
#[derive(Clone, Copy, Debug)]
pub struct HexadecimalFloatIntegers;

impl Feature<ZArch> for HexadecimalFloatIntegers {
    fn name(&self) -> &'static str {
        "hexadecimal-float-integers"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["hexadecimal-float-extensions"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        set.add(Two(0xB3C4), "CEGR", from_integer::<A, i64, u32>);
        set.add(Two(0xB3C5), "CDGR", from_integer::<A, i64, u64>);
        set.add(Two(0xB3C6), "CXGR", from_integer::<A, i64, u128>);
        set.add(Two(0xB3C8), "CGER", to_integer::<A, u32, u64>);
        set.add(Two(0xB3C9), "CGDR", to_integer::<A, u64, u64>);
        set.add(Two(0xB3CA), "CGXR", to_integer::<A, u128, u64>);
    }
}

/// The instructions that multiply, and then add or subtract.
#[derive(Clone, Copy, Debug)]
pub struct HexadecimalMultiplyAdd;

impl<A: Arch> Feature<A> for HexadecimalMultiplyAdd {
    fn name(&self) -> &'static str {
        "hexadecimal-multiply-add"
    }

    fn facilities(&self) -> &'static [u16] {
        &[MULTIPLY_ADD]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["hexadecimal-float"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB32E), "MAER", multiply_and_add::<A, Rrd, u32, false>);
        set.add(Two(0xB32F), "MSER", multiply_and_add::<A, Rrd, u32, true>);
        set.add(Two(0xB33E), "MADR", multiply_and_add::<A, Rrd, u64, false>);
        set.add(Two(0xB33F), "MSDR", multiply_and_add::<A, Rrd, u64, true>);
        set.add(Six(0xED, 0x2E), "MAE", multiply_and_add::<A, Rxf, u32, false>);
        set.add(Six(0xED, 0x2F), "MSE", multiply_and_add::<A, Rxf, u32, true>);
        set.add(Six(0xED, 0x3E), "MAD", multiply_and_add::<A, Rxf, u64, false>);
        set.add(Six(0xED, 0x3F), "MSD", multiply_and_add::<A, Rxf, u64, true>);
    }
}

/// The instructions whose extended result is not normalized.
#[derive(Clone, Copy, Debug)]
pub struct HexadecimalUnnormalized;

impl Feature<ZArch> for HexadecimalUnnormalized {
    fn name(&self) -> &'static str {
        "hexadecimal-unnormalized"
    }

    fn facilities(&self) -> &'static [u16] {
        &[UNNORMALIZED_EXTENSION]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["hexadecimal-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        use unnormalized::{Both, High, Low};
        type A = ZArch;
        set.add(Two(0xB338), "MAYLR", multiply_add_unnormalized::<A, Rrd, Low>);
        set.add(Two(0xB339), "MYLR", multiply_unnormalized::<A, Rrd, Low>);
        set.add(Two(0xB33A), "MAYR", multiply_add_unnormalized::<A, Rrd, Both>);
        set.add(Two(0xB33B), "MYR", multiply_unnormalized::<A, Rrd, Both>);
        set.add(Two(0xB33C), "MAYHR", multiply_add_unnormalized::<A, Rrd, High>);
        set.add(Two(0xB33D), "MYHR", multiply_unnormalized::<A, Rrd, High>);
        set.add(Six(0xED, 0x38), "MAYL", multiply_add_unnormalized::<A, Rxf, Low>);
        set.add(Six(0xED, 0x39), "MYL", multiply_unnormalized::<A, Rxf, Low>);
        set.add(Six(0xED, 0x3A), "MAY", multiply_add_unnormalized::<A, Rxf, Both>);
        set.add(Six(0xED, 0x3B), "MY", multiply_unnormalized::<A, Rxf, Both>);
        set.add(Six(0xED, 0x3C), "MAYH", multiply_add_unnormalized::<A, Rxf, High>);
        set.add(Six(0xED, 0x3D), "MYH", multiply_unnormalized::<A, Rxf, High>);
    }
}
