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

//! Long moves and comparisons with a length of more than 24 bits.

use super::handlers::{compare_long_extended, move_long_extended};
use crate::arch::Arch;
use crate::feature::Feature;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;

/// Long moves and comparisons with a length of more than 24 bits.
#[derive(Clone, Copy, Debug)]
pub struct CompareMoveExtended;

impl<A: Arch> Feature<A> for CompareMoveExtended {
    fn name(&self) -> &'static str {
        "compare-move-extended"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xA8), "MVCLE", move_long_extended::<A, false, 1>);
        set.add(One(0xA9), "CLCLE", compare_long_extended::<A, false, 1>);
    }
}
