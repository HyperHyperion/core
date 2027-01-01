// SPDX-License-Identifier: QPL-1.0
// IEEE.C       (C) Copyright Roger Bowler and others, 2003-2012
//              (C) Copyright Willem Konynenberg, 2001-2003
//              (C) Copyright "Fish" (David B. Trout), 2011
//              (C) Copyright Stephen R. Orso, 2016
//              (C) and others 2024
// Translated to Rust from ieee.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The binary (IEEE) floating-point instructions.
//!
//! See [`binary`](crate::float::binary) for the arithmetic.

mod arithmetic;
mod control;
mod convert;
mod divide_to_integer;

use crate::arch::{Arch, ZArch};
use crate::feature::Feature;
use crate::float::binary::{Difference, DifferenceOfProduct, Product, Quotient, Sum, SumOfProduct};
use crate::format::{Rrd, Rre, Rx, Rxf};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use arithmetic::{
    add, change_sign, compare, load_and_test, multiply_and_add, multiply_long, multiply_or_divide,
    square_root, test_class,
};
use convert::{from_integer, integer_part, lengthen, round, to_integer};
use divide_to_integer::divide_to_integer;

/// The floating-point-extension facility. It adds rounding methods, and masks to some
/// instructions.
const FLOAT_EXTENSION: u16 = 37;

/// The instructions of the first binary floating-point facility.
#[derive(Clone, Copy, Debug)]
pub struct BinaryFloat;

impl<A: Arch> Feature<A> for BinaryFloat {
    fn name(&self) -> &'static str {
        "binary-float"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["float-support"]
    }

    fn install(&self, set: &mut Installer<A>) {
        // The floating-point-control register.
        set.add(Two(0xB299), "SRNM", control::set_rounding_mode);
        set.add(Two(0xB29C), "STFPC", control::store);
        set.add(Two(0xB29D), "LFPC", control::load);
        set.add(Two(0xB384), "SFPC", control::load_from_general);
        set.add(Two(0xB38C), "EFPC", control::extract);

        // Signs and classes.
        set.add(Two(0xB300), "LPEBR", change_sign::<A, u32>(|_| false));
        set.add(Two(0xB310), "LPDBR", change_sign::<A, u64>(|_| false));
        set.add(Two(0xB340), "LPXBR", change_sign::<A, u128>(|_| false));
        set.add(Two(0xB301), "LNEBR", change_sign::<A, u32>(|_| true));
        set.add(Two(0xB311), "LNDBR", change_sign::<A, u64>(|_| true));
        set.add(Two(0xB341), "LNXBR", change_sign::<A, u128>(|_| true));
        set.add(Two(0xB303), "LCEBR", change_sign::<A, u32>(|negative| !negative));
        set.add(Two(0xB313), "LCDBR", change_sign::<A, u64>(|negative| !negative));
        set.add(Two(0xB343), "LCXBR", change_sign::<A, u128>(|negative| !negative));
        set.add(Two(0xB302), "LTEBR", load_and_test::<A, u32>);
        set.add(Two(0xB312), "LTDBR", load_and_test::<A, u64>);
        set.add(Two(0xB342), "LTXBR", load_and_test::<A, u128>);
        set.add(Six(0xED, 0x10), "TCEB", test_class::<A, u32>);
        set.add(Six(0xED, 0x11), "TCDB", test_class::<A, u64>);
        set.add(Six(0xED, 0x12), "TCXB", test_class::<A, u128>);

        // Comparison, addition and subtraction.
        set.add(Two(0xB309), "CEBR", compare::<A, Rre, u32, false>);
        set.add(Six(0xED, 0x09), "CEB", compare::<A, Rx, u32, false>);
        set.add(Two(0xB319), "CDBR", compare::<A, Rre, u64, false>);
        set.add(Six(0xED, 0x19), "CDB", compare::<A, Rx, u64, false>);
        set.add(Two(0xB349), "CXBR", compare::<A, Rre, u128, false>);
        set.add(Two(0xB308), "KEBR", compare::<A, Rre, u32, true>);
        set.add(Six(0xED, 0x08), "KEB", compare::<A, Rx, u32, true>);
        set.add(Two(0xB318), "KDBR", compare::<A, Rre, u64, true>);
        set.add(Six(0xED, 0x18), "KDB", compare::<A, Rx, u64, true>);
        set.add(Two(0xB348), "KXBR", compare::<A, Rre, u128, true>);
        set.add(Two(0xB30A), "AEBR", add::<A, Rre, u32, Sum>);
        set.add(Six(0xED, 0x0A), "AEB", add::<A, Rx, u32, Sum>);
        set.add(Two(0xB31A), "ADBR", add::<A, Rre, u64, Sum>);
        set.add(Six(0xED, 0x1A), "ADB", add::<A, Rx, u64, Sum>);
        set.add(Two(0xB34A), "AXBR", add::<A, Rre, u128, Sum>);
        set.add(Two(0xB30B), "SEBR", add::<A, Rre, u32, Difference>);
        set.add(Six(0xED, 0x0B), "SEB", add::<A, Rx, u32, Difference>);
        set.add(Two(0xB31B), "SDBR", add::<A, Rre, u64, Difference>);
        set.add(Six(0xED, 0x1B), "SDB", add::<A, Rx, u64, Difference>);
        set.add(Two(0xB34B), "SXBR", add::<A, Rre, u128, Difference>);

        // Multiplication, division and square root.
        set.add(Two(0xB317), "MEEBR", multiply_or_divide::<A, Rre, u32, Product>);
        set.add(Six(0xED, 0x17), "MEEB", multiply_or_divide::<A, Rx, u32, Product>);
        set.add(Two(0xB31C), "MDBR", multiply_or_divide::<A, Rre, u64, Product>);
        set.add(Six(0xED, 0x1C), "MDB", multiply_or_divide::<A, Rx, u64, Product>);
        set.add(Two(0xB34C), "MXBR", multiply_or_divide::<A, Rre, u128, Product>);
        set.add(Two(0xB30C), "MDEBR", multiply_long::<A, Rre, u32, u64>);
        set.add(Six(0xED, 0x0C), "MDEB", multiply_long::<A, Rx, u32, u64>);
        set.add(Two(0xB307), "MXDBR", multiply_long::<A, Rre, u64, u128>);
        set.add(Six(0xED, 0x07), "MXDB", multiply_long::<A, Rx, u64, u128>);
        set.add(Two(0xB30D), "DEBR", multiply_or_divide::<A, Rre, u32, Quotient>);
        set.add(Six(0xED, 0x0D), "DEB", multiply_or_divide::<A, Rx, u32, Quotient>);
        set.add(Two(0xB31D), "DDBR", multiply_or_divide::<A, Rre, u64, Quotient>);
        set.add(Six(0xED, 0x1D), "DDB", multiply_or_divide::<A, Rx, u64, Quotient>);
        set.add(Two(0xB34D), "DXBR", multiply_or_divide::<A, Rre, u128, Quotient>);
        set.add(Two(0xB353), "DIEBR", divide_to_integer::<A, u32>);
        set.add(Two(0xB35B), "DIDBR", divide_to_integer::<A, u64>);
        set.add(Two(0xB314), "SQEBR", square_root::<A, Rre, u32>);
        set.add(Six(0xED, 0x14), "SQEB", square_root::<A, Rx, u32>);
        set.add(Two(0xB315), "SQDBR", square_root::<A, Rre, u64>);
        set.add(Six(0xED, 0x15), "SQDB", square_root::<A, Rx, u64>);
        set.add(Two(0xB316), "SQXBR", square_root::<A, Rre, u128>);

        // Multiplication with addition or subtraction.
        set.add(Two(0xB30E), "MAEBR", multiply_and_add::<A, Rrd, u32, SumOfProduct>);
        set.add(Six(0xED, 0x0E), "MAEB", multiply_and_add::<A, Rxf, u32, SumOfProduct>);
        set.add(Two(0xB31E), "MADBR", multiply_and_add::<A, Rrd, u64, SumOfProduct>);
        set.add(Six(0xED, 0x1E), "MADB", multiply_and_add::<A, Rxf, u64, SumOfProduct>);
        set.add(Two(0xB30F), "MSEBR", multiply_and_add::<A, Rrd, u32, DifferenceOfProduct>);
        set.add(Six(0xED, 0x0F), "MSEB", multiply_and_add::<A, Rxf, u32, DifferenceOfProduct>);
        set.add(Two(0xB31F), "MSDBR", multiply_and_add::<A, Rrd, u64, DifferenceOfProduct>);
        set.add(Six(0xED, 0x1F), "MSDB", multiply_and_add::<A, Rxf, u64, DifferenceOfProduct>);

        // Sizes.
        set.add(Two(0xB304), "LDEBR", lengthen::<A, Rre, u32, u64>);
        set.add(Six(0xED, 0x04), "LDEB", lengthen::<A, Rx, u32, u64>);
        set.add(Two(0xB305), "LXDBR", lengthen::<A, Rre, u64, u128>);
        set.add(Six(0xED, 0x05), "LXDB", lengthen::<A, Rx, u64, u128>);
        set.add(Two(0xB306), "LXEBR", lengthen::<A, Rre, u32, u128>);
        set.add(Six(0xED, 0x06), "LXEB", lengthen::<A, Rx, u32, u128>);
        set.add(Two(0xB344), "LEDBR", round::<A, u64, u32>);
        set.add(Two(0xB345), "LDXBR", round::<A, u128, u64>);
        set.add(Two(0xB346), "LEXBR", round::<A, u128, u32>);

        // Integers.
        set.add(Two(0xB357), "FIEBR", integer_part::<A, u32>);
        set.add(Two(0xB35F), "FIDBR", integer_part::<A, u64>);
        set.add(Two(0xB347), "FIXBR", integer_part::<A, u128>);
        set.add(Two(0xB394), "CEFBR", from_integer::<A, i32, u32>);
        set.add(Two(0xB395), "CDFBR", from_integer::<A, i32, u64>);
        set.add(Two(0xB396), "CXFBR", from_integer::<A, i32, u128>);
        set.add(Two(0xB398), "CFEBR", to_integer::<A, u32, u32, true>);
        set.add(Two(0xB399), "CFDBR", to_integer::<A, u64, u32, true>);
        set.add(Two(0xB39A), "CFXBR", to_integer::<A, u128, u32, true>);
    }
}

/// The instructions that convert 64-bit integers.
#[derive(Clone, Copy, Debug)]
pub struct BinaryFloatIntegers;

impl Feature<ZArch> for BinaryFloatIntegers {
    fn name(&self) -> &'static str {
        "binary-float-integers"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["binary-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        set.add(Two(0xB3A4), "CEGBR", from_integer::<A, i64, u32>);
        set.add(Two(0xB3A5), "CDGBR", from_integer::<A, i64, u64>);
        set.add(Two(0xB3A6), "CXGBR", from_integer::<A, i64, u128>);
        set.add(Two(0xB3A8), "CGEBR", to_integer::<A, u32, u64, true>);
        set.add(Two(0xB3A9), "CGDBR", to_integer::<A, u64, u64, true>);
        set.add(Two(0xB3AA), "CGXBR", to_integer::<A, u128, u64, true>);
    }
}

/// The floating-point-extension facility: integers without a sign, one more rounding method,
/// and masks that control the rounding of more instructions.
#[derive(Clone, Copy, Debug)]
pub struct FloatExtension;

impl Feature<ZArch> for FloatExtension {
    fn name(&self) -> &'static str {
        "float-extension"
    }

    fn facilities(&self) -> &'static [u16] {
        &[FLOAT_EXTENSION]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["binary-float-integers"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        type A = ZArch;
        set.add(Two(0xB2B8), "SRNMB", control::set_wide_rounding_mode);
        set.add(Two(0xB390), "CELFBR", from_integer::<A, u32, u32>);
        set.add(Two(0xB391), "CDLFBR", from_integer::<A, u32, u64>);
        set.add(Two(0xB392), "CXLFBR", from_integer::<A, u32, u128>);
        set.add(Two(0xB39C), "CLFEBR", to_integer::<A, u32, u32, false>);
        set.add(Two(0xB39D), "CLFDBR", to_integer::<A, u64, u32, false>);
        set.add(Two(0xB39E), "CLFXBR", to_integer::<A, u128, u32, false>);
        set.add(Two(0xB3A0), "CELGBR", from_integer::<A, u64, u32>);
        set.add(Two(0xB3A1), "CDLGBR", from_integer::<A, u64, u64>);
        set.add(Two(0xB3A2), "CXLGBR", from_integer::<A, u64, u128>);
        set.add(Two(0xB3AC), "CLGEBR", to_integer::<A, u32, u64, false>);
        set.add(Two(0xB3AD), "CLGDBR", to_integer::<A, u64, u64, false>);
        set.add(Two(0xB3AE), "CLGXBR", to_integer::<A, u128, u64, false>);
    }
}
