// SPDX-License-Identifier: QPL-1.0
// XSTORE.C     (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from xstore.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `MOVE PAGE`.
//!
//! The CPU has no expanded storage. Thus a page that is not in main storage is not
//! available.

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rre};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;
use crate::translation::Place;

/// Register 0 contains the key for the first operand.
const FIRST_KEY: u32 = 0x800;
/// Register 0 contains the key for the second operand.
const SECOND_KEY: u32 = 0x400;
/// A page that is not available causes a condition code, and not an interruption.
const CONDITION_OPTION: u32 = 0x100;
/// The bits of register 0 that must be zero.
const RESERVED: u32 = 0xF000;
/// The bit in the translation-exception identification that tells that `MVPG` caused the
/// exception.
const MOVE_PAGE: u64 = 4;
/// The size of a page.
const PAGE: usize = 4096;

/// `MVPG`: copies a page.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each register contains an address in a page. Register 0 contains
///   options.
pub(super) fn move_page<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let options: u32 = cpu.register(Register::new(0));
    let has = |option: u32| options & option != 0;
    let given = options as u8 & 0xF0;
    if has(FIRST_KEY | SECOND_KEY) {
        cpu.require_key(given)?;
    }
    if has(RESERVED) || has(FIRST_KEY) && has(SECOND_KEY) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let page = |register: Register| {
        let at = cpu.register_operand(register);
        Location { address: at.address & !(PAGE as u64 - 1), ..at }
    };
    let (to, from) = (page(op.r1), page(op.r2));
    if A::translates(&cpu.psw) {
        for (at, access, condition) in [(from, Access::Fetch, 2), (to, Access::Store, 1)] {
            let Err(fault) = cpu.map(at) else { continue };
            let is_page_fault = fault.code == ProgramCode::PAGE_TRANSLATION;
            if has(CONDITION_OPTION) && is_page_fault && matches!(fault.place, Place::Page(_)) {
                cpu.psw.condition = condition;
                return Ok(());
            }
            let trap = cpu.translation_exception(fault, at, Some(access));
            if is_page_fault {
                cpu.translation_address |= MOVE_PAGE;
                cpu.operand_identification = op.r1.number() << 4 | op.r2.number();
            }
            return Err(trap);
        }
    }

    let key = |option: u32| if has(option) { given } else { cpu.psw.key };
    let (to_key, from_key) = (key(FIRST_KEY), key(SECOND_KEY));
    let to = cpu.with_psw(|psw| psw.key = to_key, |cpu| cpu.span(to, 1, Access::Store))?;
    // The override for the first bytes of storage does not apply to a full page. Thus
    // examine the last byte.
    let last = Location { address: from.address | (PAGE as u64 - 1), ..from };
    let last = cpu.with_psw(|psw| psw.key = from_key, |cpu| cpu.span(last, 1, Access::Fetch))?;
    let mut bytes = [0; PAGE];
    cpu.storage().read(last.at(0) & !(PAGE as u64 - 1), &mut bytes)?;
    cpu.storage().write(to.at(0), &bytes)?;
    cpu.psw.condition = 0;
    Ok(())
}
