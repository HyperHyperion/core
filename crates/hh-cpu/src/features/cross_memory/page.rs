// SPDX-License-Identifier: QPL-1.0
// XSTORE.C     (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from xstore.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! `MOVE PAGE`.

use hh_storage::ExpandedBlock;

use crate::access::Access;
use crate::cpu::Cpu;
use crate::features::expanded_storage::ExpandedPage;
use crate::format::{Register, Rre};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;
use crate::translation::{Fault, PageEntry, Place};

/// Register 0 contains the key for the first operand.
const FIRST_KEY: u32 = 0x800;
/// Register 0 contains the key for the second operand.
const SECOND_KEY: u32 = 0x400;
/// The program will use the first operand soon. Thus the page must be in main storage.
const DESTINATION_REFERENCE: u32 = 0x200;
/// A page that is not available causes a condition code, and not an interruption.
const CONDITION_OPTION: u32 = 0x100;
/// The bits of register 0 that must be zero.
const RESERVED: u32 = 0xF000;
/// The bit in the translation-exception identification that tells that `MVPG` caused the
/// exception.
const MOVE_PAGE: u64 = 4;
/// The size of a page.
const PAGE: u64 = 4096;
/// The first page is not available.
const NO_FIRST_PAGE: u8 = 1;
/// The second page is not available.
const NO_SECOND_PAGE: u8 = 2;

/// `MVPG`: copies a page. One of the two pages can be in expanded storage.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Each register contains an address in a page. Register 0 contains
///   options.
pub(super) fn move_page<A: PageEntry>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let options: u32 = cpu.register(Register::new(0));
    let has = |option: u32| options & option != 0;
    let given = options as u8 & 0xF0;
    if has(FIRST_KEY | SECOND_KEY) {
        cpu.require_key(given)?;
    }
    if has(RESERVED) || has(FIRST_KEY) && has(SECOND_KEY) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let page = |register: Register, key: u32, access| {
        let at = cpu.register_operand(register);
        let at = Location { address: at.address & !(PAGE - 1), ..at };
        Operand { at, access, key: if has(key) { given } else { cpu.psw.key } }
    };
    let to = page(op.r1, FIRST_KEY, Access::Store);
    let from = page(op.r2, SECOND_KEY, Access::Fetch);

    let (mut expanded_to, mut expanded_from) = (None, None);
    if A::translates(&cpu.psw) {
        for (page, expanded, condition) in
            [(&from, &mut expanded_from, NO_SECOND_PAGE), (&to, &mut expanded_to, NO_FIRST_PAGE)]
        {
            let Err(fault) = cpu.map(page.at) else { continue };
            if matches!(fault.place, Place::Page(_)) {
                *expanded = ExpandedPage::find(cpu, page.at)?;
            }
            if expanded.is_none() {
                return page.report_fault(cpu, op, fault, condition);
            }
        }
    }
    // The program cannot use this page now, but address translation found no error.
    let locked = Fault { code: ProgramCode::PAGE_TRANSLATION, place: Place::Page(0) };
    if let Some(page) = &expanded_to {
        page.require_store(cpu)?;
        if expanded_from.is_some() || has(DESTINATION_REFERENCE) || !page.is_available(cpu) {
            return to.report_fault(cpu, op, locked, NO_FIRST_PAGE);
        }
    }
    if expanded_from.as_ref().is_some_and(|page| !page.is_available(cpu)) {
        // Hyperion gives the same condition code as for the first page.
        return from.report_fault(cpu, op, locked, NO_FIRST_PAGE);
    }

    // Examine the two operands before the CPU changes one of them.
    let to_absolute = to.absolute(cpu, expanded_to.as_ref())?;
    let from_absolute = from.absolute(cpu, expanded_from.as_ref())?;
    let mut bytes: ExpandedBlock = [0; _];
    match &expanded_from {
        Some(page) => page.read(cpu, &mut bytes)?,
        None => cpu.storage().read(from_absolute, &mut bytes)?,
    }
    match &expanded_to {
        Some(page) => page.write(cpu, &bytes)?,
        None => cpu.storage().write(to_absolute, &bytes)?,
    }
    cpu.psw.condition = 0;
    Ok(())
}

/// One of the two pages.
struct Operand {
    /// The logical address.
    at: Location,
    /// The type of access.
    access: Access,
    /// The access key, in the high four bits.
    key: u8,
}

impl Operand {
    /// Reports a page that is not available, with a condition code or with an exception.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the operands of the instruction. Register 0 contains options.
    /// - `fault`: the reason.
    /// - `condition`: the condition code.
    fn report_fault<A: PageEntry>(
        &self,
        cpu: &mut Cpu<A>,
        op: Rre,
        fault: Fault,
        condition: u8,
    ) -> Result<(), Trap> {
        let options: u32 = cpu.register(Register::new(0));
        let is_page_fault = fault.code == ProgramCode::PAGE_TRANSLATION;
        if options & CONDITION_OPTION != 0 && is_page_fault && matches!(fault.place, Place::Page(_))
        {
            cpu.psw.condition = condition;
            return Ok(());
        }
        let trap = cpu.translation_exception(fault, self.at, Some(self.access));
        if is_page_fault {
            cpu.translation_address |= MOVE_PAGE;
            cpu.operand_identification = op.r1.number() << 4 | op.r2.number();
        }
        Err(trap)
    }

    /// Examines the protection of the page, and returns its absolute address. The result has no
    /// meaning if the page is in expanded storage.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `expanded`: the page in expanded storage, if it is there.
    fn absolute<A: PageEntry>(
        &self,
        cpu: &mut Cpu<A>,
        expanded: Option<&ExpandedPage>,
    ) -> Result<u64, Trap> {
        if let Some(page) = expanded {
            return page.require_key(cpu, self.key, self.access).map(|()| 0);
        }
        // The override for the first bytes of storage does not apply to a full page. Thus
        // examine the last byte for a fetch.
        let last = if self.access == Access::Fetch { PAGE - 1 } else { 0 };
        let at = Location { address: self.at.address | last, ..self.at };
        let span = cpu.with_psw(|psw| psw.key = self.key, |cpu| cpu.span(at, 1, self.access))?;
        Ok(span.at(0) & !(PAGE - 1))
    }
}
