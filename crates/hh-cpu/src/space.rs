// SPDX-License-Identifier: QPL-1.0

//! Logical addresses and the address spaces that contain them.

use crate::format::Register;

/// Tells how the CPU finds the address space of an operand.
///
/// The PSW usually selects one address space for all operands. In the
/// access-register mode, the register that contains the address selects an access
/// register. Thus each storage operand must keep the number of its register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space(u8);

impl Space {
    /// The address space of instructions. It is the home space in the home-space mode,
    /// and the primary space in all other modes.
    pub const INSTRUCTION: Self = Self(16);
    /// The primary address space, for which the PSW does not matter.
    pub const PRIMARY: Self = Self(17);
    /// The secondary address space, for which the PSW does not matter.
    pub const SECONDARY: Self = Self(18);
    /// The home address space, for which the PSW does not matter.
    pub const HOME: Self = Self(19);
    /// No address space. The address is a real address.
    pub const REAL: Self = Self(20);
    /// Add this number to a register number to use the access register in all modes.
    const ACCESS_LIST: u8 = 32;

    /// Returns the address space that an access register selects, for which the PSW
    /// does not matter.
    ///
    /// - `register`: the number of the access register.
    pub fn of_access_register(register: Register) -> Self {
        Self(Self::ACCESS_LIST + register.number())
    }

    /// Returns the register that the operand uses, and true if the PSW does not
    /// matter. It returns `None` for the address spaces that have a name.
    #[inline(always)]
    pub(crate) fn register(self) -> Option<(Register, bool)> {
        match self.0 {
            0..16 => Some((Register::new(self.0), false)),
            Self::ACCESS_LIST.. => Some((Register::new(self.0), true)),
            _ => None,
        }
    }

    /// Returns true if the operand uses the address space that the PSW selects.
    #[inline(always)]
    pub(crate) fn is_selected_by_psw(self) -> bool {
        self.0 < 16
    }

    /// Makes a location in this address space.
    ///
    /// - `address`: the address. It must not have more bits than the address mode.
    #[inline(always)]
    pub fn at(self, address: u64) -> Location {
        Location { address, space: self }
    }
}

impl From<Register> for Space {
    /// Returns the address space of an operand.
    ///
    /// - `register`: the general register that contains the address, or the base
    ///   register.
    #[inline(always)]
    fn from(register: Register) -> Self {
        Self(register.number())
    }
}

/// The place of a storage operand: a logical address and its address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// The address. It has no more bits than the address mode.
    pub address: u64,
    /// The address space.
    pub space: Space,
}
