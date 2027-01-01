// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Translation of long operands.
//!
//! This version does not contain the Unicode instructions of the feature. Each of

//! The parsing-enhancement facility: searches for characters with a table.

use super::handlers::find_function;
use crate::arch::Arch;
use crate::feature::Feature;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;

/// The parsing-enhancement facility.
#[derive(Clone, Copy, Debug)]
pub struct ParsingEnhancement;

impl<A: Arch> Feature<A> for ParsingEnhancement {
    fn name(&self) -> &'static str {
        "parsing-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[26]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB9BD), "TRTRE", find_function::<A, true>);
        set.add(Two(0xB9BF), "TRTE", find_function::<A, false>);
    }
}
