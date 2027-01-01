// SPDX-License-Identifier: QPL-1.0

//! Interlocked-access facility 2.
//!
//! The facility has no instructions. It tells the guest that instructions such
//! as `NI` and `OI` change a byte as one interlocked operation. They always do
//! so in this emulator. Thus this feature only reports the facility bit.

use crate::arch::Arch;
use crate::feature::Feature;
use crate::instruction_set::Installer;

/// Interlocked-access facility 2.
#[derive(Clone, Copy, Debug)]
pub struct InterlockedAccess2;

impl<A: Arch> Feature<A> for InterlockedAccess2 {
    fn name(&self) -> &'static str {
        "interlocked-access-2"
    }

    fn facilities(&self) -> &'static [u16] {
        &[52]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}
