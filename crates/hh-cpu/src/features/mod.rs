// SPDX-License-Identifier: QPL-1.0

//! The CPU features that this crate contains, and the usual selection for each
//! architecture.
//!
//! Each module is one feature. A module uses the public interface of the crate,
//! and does not use a different feature. Shared handlers are in
//! [`handlers`] and in [`operation`](crate::operation).

pub mod access_registers;
pub mod bimodal_addressing;
pub mod checksum;
pub mod clock;
pub mod compare_move_extended;
pub mod compare_until_substring_equal;
pub mod control;
pub mod execute_extensions;
pub mod extended_translation;
pub mod facility_list;
pub mod general;
pub mod handlers;
pub mod interlocked_access;
pub mod long_displacement;
pub mod relative_immediate;
pub mod storage_key;
pub mod string_instruction;
pub mod z_architecture;

use crate::arch::{Arch, DefaultFeature, Esa390, S370, ZArch};

pub use access_registers::AccessRegisters;
pub use bimodal_addressing::BimodalAddressing;
pub use checksum::Checksum;
pub use clock::{ExtendedClock, StoreClockFast, Timing};
pub use compare_move_extended::CompareMoveExtended;
pub use compare_until_substring_equal::CompareUntilSubstringEqual;
pub use control::{Control, RealAddressAccess};
pub use execute_extensions::ExecuteExtensions;
pub use extended_translation::ExtendedTranslation;
pub use facility_list::FacilityList;
pub use general::General;
pub use interlocked_access::InterlockedAccess2;
pub use long_displacement::LongDisplacement;
pub use relative_immediate::RelativeImmediate;
pub use storage_key::{StorageKey2K, StorageKeyExtended};
pub use string_instruction::StringInstruction;
pub use z_architecture::ZArchitecture;

/// Returns the features for S/370. The real machines did not have the features
/// that are off. The operator can turn them on.
pub(crate) fn s370() -> Vec<DefaultFeature<S370>> {
    vec![
        (&General, true),
        (&Control, true),
        (&Timing, true),
        (&StorageKey2K, true),
        (&StorageKeyExtended, false),
        (&RelativeImmediate, false),
        (&BimodalAddressing, false),
        (&StringInstruction, false),
        (&CompareUntilSubstringEqual, false),
        (&CompareMoveExtended, false),
        (&Checksum, false),
        (&ExtendedTranslation, false),
    ]
}

/// Returns the features that ESA/390 and z/Architecture have in common.
///
/// - `wide`: true for z/Architecture. The real ESA/390 machines did not have the
///   features that depend on it, but the operator can turn them on.
fn modern<A: Arch>(wide: bool) -> Vec<DefaultFeature<A>> {
    vec![
        (&General, true),
        (&Control, true),
        (&Timing, true),
        (&ExtendedClock, true),
        (&RealAddressAccess, true),
        (&StorageKeyExtended, true),
        (&RelativeImmediate, true),
        (&BimodalAddressing, true),
        (&AccessRegisters, true),
        (&StringInstruction, true),
        (&CompareUntilSubstringEqual, true),
        (&CompareMoveExtended, true),
        (&Checksum, true),
        (&ExtendedTranslation, true),
        (&FacilityList, true),
        (&ExecuteExtensions, wide),
        (&InterlockedAccess2, true),
    ]
}

/// Returns the features for ESA/390.
pub(crate) fn esa390() -> Vec<DefaultFeature<Esa390>> {
    modern(false)
}

/// Returns the features for z/Architecture.
pub(crate) fn z_architecture() -> Vec<DefaultFeature<ZArch>> {
    let mut features = modern(true);
    features.extend([
        (&ZArchitecture as _, true),
        (&LongDisplacement as _, true),
        (&StoreClockFast as _, true),
    ]);
    features
}
