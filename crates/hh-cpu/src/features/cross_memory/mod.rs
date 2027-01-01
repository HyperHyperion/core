// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that use more than one address space.
//!
//! A program can call a program in a different address space, and can move data between
//! address spaces. See [`translation`](crate::translation) for address spaces, and
//! [`linkage_stack`](crate::linkage_stack) for the stack.

mod call;
mod moves;
mod page;
mod stack;
mod subspace;
mod transfer;

use crate::arch::Arch;
use crate::feature::Feature;
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Nibble, One, Two};
use crate::linkage_stack::StackFormat;
use crate::translation::PageEntry;
use crate::translation::SPACE_NUMBER_REUSE;

/// The facility for `MVCOS`.
const OPTIONAL_SPECIFICATIONS: u16 = 27;

/// A primary and a secondary address space.
#[derive(Clone, Copy, Debug)]
pub struct DualAddressSpace;

impl<A: Arch> Feature<A> for DualAddressSpace {
    fn name(&self) -> &'static str {
        "dual-address-space"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["address-space-control"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB218), "PC", call::program_call);
        set.add(Two(0xB225), "SSAR", transfer::set_secondary::<A, false>);
        set.add(Two(0xB226), "EPAR", transfer::extract_primary::<A, false>);
        set.add(Two(0xB227), "ESAR", transfer::extract_secondary::<A, false>);
        set.add(Two(0xB228), "PT", transfer::program_transfer::<A, false>);
        set.add(Two(0xE500), "LASP", transfer::load_parameters);
        set.add(One(0xD9), "MVCK", moves::move_with_key);
        set.add(One(0xDA), "MVCP", moves::move_to_primary);
        set.add(One(0xDB), "MVCS", moves::move_to_secondary);
    }
}

/// The ASN-and-LX-reuse facility: each address-space number has an instance number. Thus
/// the control program can use the number again.
#[derive(Clone, Copy, Debug)]
pub struct SpaceNumberReuse;

impl<A: Arch> Feature<A> for SpaceNumberReuse {
    fn name(&self) -> &'static str {
        "asn-and-lx-reuse"
    }

    fn facilities(&self) -> &'static [u16] {
        &[SPACE_NUMBER_REUSE]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["dual-address-space"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB99A), "EPAIR", transfer::extract_primary::<A, true>);
        set.add(Two(0xB99B), "ESAIR", transfer::extract_secondary::<A, true>);
        set.add(Two(0xB99E), "PTI", transfer::program_transfer::<A, true>);
        set.add(Two(0xB99F), "SSAIR", transfer::set_secondary::<A, true>);
    }
}

/// The linkage stack.
#[derive(Clone, Copy, Debug)]
pub struct LinkageStack;

impl<A: StackFormat> Feature<A> for LinkageStack {
    fn name(&self) -> &'static str {
        "linkage-stack"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["access-registers", "dual-address-space"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0x0101), "PR", stack::program_return);
        set.add(Two(0xB240), "BAKR", stack::branch_and_stack);
        set.add(Two(0xB247), "MSTA", stack::modify_stacked_state);
        set.add(Two(0xB249), "EREG", stack::extract_stacked_registers::<A, u32>);
        set.add(Two(0xB24A), "ESTA", stack::extract_stacked_state);
        if A::PSW_SIZE == 16 {
            set.add(Two(0xB90E), "EREGG", stack::extract_stacked_registers::<A, u64>);
        }
    }
}

/// Address spaces that share most of their storage.
#[derive(Clone, Copy, Debug)]
pub struct SubspaceGroup;

impl<A: Arch> Feature<A> for SubspaceGroup {
    fn name(&self) -> &'static str {
        "subspace-group"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["access-registers", "dual-address-space"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB258), "BSG", subspace::branch_in_subspace_group);
    }
}

/// The branch that gives a program less authority for a time.
#[derive(Clone, Copy, Debug)]
pub struct BranchAndSetAuthority;

impl<A: Arch> Feature<A> for BranchAndSetAuthority {
    fn name(&self) -> &'static str {
        "branch-and-set-authority"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["access-registers"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB25A), "BSA", subspace::branch_and_set_authority);
    }
}

/// The instructions that move bytes with a different access key for one operand.
#[derive(Clone, Copy, Debug)]
pub struct MoveWithKey;

impl<A: Arch> Feature<A> for MoveWithKey {
    fn name(&self) -> &'static str {
        "move-with-source-or-destination-key"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xE50E), "MVCSK", moves::move_with_source_key);
        set.add(Two(0xE50F), "MVCDK", moves::move_with_destination_key);
    }
}

/// The instruction that moves one page.
#[derive(Clone, Copy, Debug)]
pub struct MovePage;

impl<A: PageEntry> Feature<A> for MovePage {
    fn name(&self) -> &'static str {
        "move-page"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB254), "MVPG", page::move_page);
    }
}

/// The instruction that moves up to 4096 bytes, with a key and an address space for each
/// operand.
#[derive(Clone, Copy, Debug)]
pub struct MoveWithOptionalSpecifications;

impl<A: Arch> Feature<A> for MoveWithOptionalSpecifications {
    fn name(&self) -> &'static str {
        "move-with-optional-specifications"
    }

    fn facilities(&self) -> &'static [u16] {
        &[OPTIONAL_SPECIFICATIONS]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["access-registers", "dual-address-space"]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Nibble(0xC8, 0x0), "MVCOS", moves::move_with_optional_specifications);
    }
}
