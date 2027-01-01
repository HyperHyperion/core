// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// UPT \& CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The execute-extensions facility: `EXECUTE RELATIVE LONG`.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Ril;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Nibble;
use crate::program::Trap;

/// The execute-extensions facility.
#[derive(Clone, Copy, Debug)]
pub struct ExecuteExtensions;

impl<A: Arch> Feature<A> for ExecuteExtensions {
    fn name(&self) -> &'static str {
        "execute-extensions"
    }

    fn facilities(&self) -> &'static [u16] {
        &[35]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["relative-immediate"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Nibble(0xC6, 0x0), "EXRL", execute_relative_long);
    }
}

/// `EXRL`: executes the instruction at a relative address.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. The low byte of `r1` changes the target instruction.
fn execute_relative_long<A: Arch>(cpu: &mut Cpu<A>, op: Ril) -> Result<(), Trap> {
    let modifier = if op.r1.index() == 0 { 0 } else { cpu.register(op.r1) };
    cpu.execute_at(cpu.relative_address(op.i2), modifier)
}
