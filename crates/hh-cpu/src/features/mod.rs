// SPDX-License-Identifier: QPL-1.0

//! The CPU features that this crate contains, and the usual selection for each
//! architecture.
//!
//! Each module is one feature. A module uses the public interface of the crate,
//! and does not use a different feature. Shared handlers are in
//! [`handlers`] and in [`operation`](crate::operation).

pub mod access_registers;
pub mod address_space_control;
pub mod address_translation;
pub mod bimodal_addressing;
pub mod binary_float;
pub mod channel_subsystem_call;
mod channels;
pub mod checksum;
pub mod clock;
pub mod clock_steering;
pub mod compare_move_extended;
pub mod compare_swap_store;
pub mod compare_until_substring_equal;
pub mod compression;
pub mod control;
pub mod cross_memory;
pub mod decimal;
pub mod decimal_float;
pub mod diagnose;
pub mod execute_extensions;
pub mod expanded_storage;
pub mod extended_immediate;
pub mod extended_translation;
pub mod extended_translation_2;
pub mod extended_translation_3;
pub mod facility_45;
pub mod facility_list;
pub mod float_format_conversion;
pub mod float_operation;
pub mod float_support;
pub mod general;
pub mod general_instructions_extension;
pub mod handlers;
pub mod hexadecimal_float;
pub mod interlocked_access;
pub mod load_store_on_condition_2;
pub mod long_displacement;
pub mod message_security;
pub mod miscellaneous_extensions;
pub mod mvs_assist;
pub mod n3_instructions;
pub mod page_lock;
pub mod parsing_enhancement;
pub mod perform_locked_operation;
pub mod program_status;
mod queued_io;
pub mod relative_immediate;
pub mod service_call;
pub mod signal_processor;
pub mod storage_key;
pub mod string_instruction;
pub mod subchannel;
pub mod system_information;
pub mod tracing;
pub mod transactional_execution;
pub mod translation_enhancement;
pub mod trap;
pub mod vector;
pub mod z_architecture;

use crate::arch::{DefaultFeature, Esa390, S370, ZArch};
use crate::linkage_stack::StackFormat;
use crate::translation::PageEntry;

pub use crate::interpretive::InterpretiveExecution;
pub use access_registers::AccessRegisters;
pub use address_space_control::{AddressSpaceControl, AddressSpaceControlFast};
pub use address_translation::{
    ACCESS_INDICATION, AddressTranslation, BroadcastPurging, FacilityOption, IPTE_RANGE,
    LOCAL_PURGING,
};
pub use bimodal_addressing::BimodalAddressing;
pub use binary_float::{BinaryFloat, BinaryFloatIntegers, FloatExtension};
pub use channel_subsystem_call::ChannelSubsystemCall;
pub use channels::{ChannelSetSwitching, Channels};
pub use checksum::Checksum;
pub use clock::{ExtendedClock, ExtractCpuTime, StoreClockFast, Timing};
pub use clock_steering::ClockSteering;
pub use compare_move_extended::CompareMoveExtended;
pub use compare_swap_store::{CompareSwapStore, CompareSwapStore2};
pub use compare_until_substring_equal::CompareUntilSubstringEqual;
pub use compression::{Compression, CompressionEnhancement};
pub use control::{Control, RealAddressAccess};
pub use cross_memory::{
    BranchAndSetAuthority, DualAddressSpace, LinkageStack, MovePage, MoveWithKey,
    MoveWithOptionalSpecifications, SpaceNumberReuse, SubspaceGroup,
};
pub use decimal::Decimal;
pub use decimal_float::{
    DecimalFloat, DecimalFloatIntegers, DecimalFloatPacked, DecimalFloatZoned,
    FloatSupportEnhancement,
};
pub use diagnose::Diagnose;
pub use execute_extensions::ExecuteExtensions;
pub use expanded_storage::Expanded;
pub use extended_immediate::ExtendedImmediate;
pub use extended_translation::ExtendedTranslation;
pub use extended_translation_2::{ExtendedTranslation2, ExtendedTranslation2Enhancement};
pub use extended_translation_3::{ExtendedTranslation3, ExtendedTranslation3Enhancement};
pub use facility_45::{
    DistinctOperands, HighWords, InterlockedAccess1, LoadStoreOnCondition, PopulationCount,
};
pub use facility_list::FacilityList;
pub use float_format_conversion::FloatFormatConversion;
pub use float_operation::FloatOperation;
pub use float_support::{FloatRegisterTransfer, FloatSignHandling, FloatSupport};
pub use general::General;
pub use general_instructions_extension::GeneralInstructionsExtension;
pub use hexadecimal_float::{
    HexadecimalFloat, HexadecimalFloatExtensions, HexadecimalFloatIntegers, HexadecimalMultiplyAdd,
    HexadecimalUnnormalized, SquareRoot,
};
pub use interlocked_access::InterlockedAccess2;
pub use load_store_on_condition_2::LoadStoreOnCondition2;
pub use long_displacement::LongDisplacement;
pub use message_security::MessageSecurity;
pub use miscellaneous_extensions::{
    MiscellaneousExtensions1, MiscellaneousExtensions2, MiscellaneousExtensions3,
    MiscellaneousExtensions4,
};
pub use mvs_assist::{AssistState, MvsAssist, MvsAssist370};
pub use n3_instructions::N3Instructions;
pub use page_lock::PageLock;
pub use parsing_enhancement::ParsingEnhancement;
pub use perform_locked_operation::PerformLockedOperation;
pub use program_status::{BreakingEventAddress, ProgramParameter};
pub use queued_io::{QueueBufferState, QueuedDirectIo, ThinInterruption, VectorSummary};
pub use relative_immediate::RelativeImmediate;
pub use service_call::ServiceCall;
pub use signal_processor::{SenseRunningStatus, SignalProcessor, Z_ARCHITECTURE_MODE};
pub use storage_key::{
    ConditionalStorageKey, InsertReferenceBitsMultiple, ResetReferenceBitsMultiple, StorageKey2K,
    StorageKeyExtended,
};
pub use string_instruction::StringInstruction;
pub use subchannel::{CancelSubchannel, SubchannelControl};
pub use system_information::{ConfigurationTopology, StoreSystemInformation};
pub use tracing::{Tracing, TracingLong};
pub use transactional_execution::{ConstrainedTransactionalExecution, TransactionalExecution};
pub use translation_enhancement::{
    EnhancedTranslation1, TranslationEnhancement1, TranslationEnhancement2,
};
pub use trap::{ResumeProgram, TrapProgram};
pub use vector::{
    NeuralNetworkAssist, VectorEnhancements1, VectorEnhancements2, VectorEnhancements3,
    VectorFacility, VectorPackedDecimal, VectorPackedDecimalEnhancements1,
    VectorPackedDecimalEnhancements2, VectorPackedDecimalEnhancements3,
};
pub use z_architecture::ZArchitecture;

/// Returns the features for S/370. The real machines did not have the features
/// that are off. The operator can turn them on.
pub(crate) fn s370() -> Vec<DefaultFeature<S370>> {
    vec![
        (&General, true),
        (&Decimal, true),
        (&HexadecimalFloat, true),
        (&Control, true),
        (&Diagnose, true),
        (&AddressTranslation, true),
        (&StoreSystemInformation, true),
        (&AddressSpaceControl, true),
        (&DualAddressSpace, true),
        (&Timing, true),
        (&StorageKey2K, true),
        (&SignalProcessor, true),
        (&MvsAssist, true),
        (&MvsAssist370, true),
        (&Channels, true),
        (&ChannelSetSwitching, true),
        (&StorageKeyExtended, false),
        (&RelativeImmediate, false),
        (&BimodalAddressing, false),
        (&StringInstruction, false),
        (&CompareUntilSubstringEqual, false),
        (&CompareMoveExtended, false),
        (&Checksum, false),
        (&ExtendedTranslation, false),
        (&ExtendedTranslation2, false),
        (&ExtendedTranslation3, false),
        (&SquareRoot, false),
        (&FloatSupport, false),
        (&HexadecimalFloatExtensions, false),
        (&HexadecimalMultiplyAdd, false),
        (&FloatSignHandling, false),
    ]
}

/// Returns the features that ESA/390 and z/Architecture have in common.
///
/// - `wide`: true for z/Architecture. The real ESA/390 machines did not have the
///   features that depend on it, but the operator can turn them on.
fn modern<A: StackFormat + PageEntry + AssistState>(wide: bool) -> Vec<DefaultFeature<A>> {
    vec![
        (&General, true),
        (&Decimal, true),
        (&HexadecimalFloat, true),
        (&SquareRoot, true),
        (&FloatSupport, true),
        (&HexadecimalFloatExtensions, true),
        (&HexadecimalMultiplyAdd, wide),
        (&FloatSignHandling, wide),
        (&BinaryFloat, true),
        (&FloatFormatConversion, true),
        (&Control, true),
        (&Diagnose, true),
        (&AddressTranslation, true),
        (&BroadcastPurging, true),
        (&PageLock, true),
        (&MvsAssist, true),
        (&SignalProcessor, true),
        (&SubchannelControl, true),
        (&CancelSubchannel, true),
        (&ChannelSubsystemCall, true),
        (&QueuedDirectIo, true),
        (&ServiceCall, true),
        (&InterpretiveExecution, true),
        (&StoreSystemInformation, true),
        (&AddressSpaceControl, true),
        (&AddressSpaceControlFast, true),
        (&Timing, true),
        (&ExtendedClock, true),
        (&RealAddressAccess, true),
        (&StorageKeyExtended, true),
        (&RelativeImmediate, true),
        (&BimodalAddressing, true),
        (&AccessRegisters, true),
        (&DualAddressSpace, true),
        (&LinkageStack, true),
        (&SubspaceGroup, true),
        (&BranchAndSetAuthority, true),
        (&TrapProgram, true),
        (&ResumeProgram, true),
        (&Tracing, true),
        (&MoveWithKey, true),
        (&MovePage, true),
        (&Expanded, true),
        (&StringInstruction, true),
        (&CompareUntilSubstringEqual, true),
        (&CompareMoveExtended, true),
        (&Checksum, true),
        (&Compression, true),
        (&ExtendedTranslation, true),
        (&FacilityList, true),
        (&ExecuteExtensions, wide),
        (&InterlockedAccess2, true),
        (&N3Instructions, true),
        (&ExtendedTranslation2, true),
        (&ExtendedTranslation2Enhancement, wide),
        (&ExtendedTranslation3, wide),
        (&ExtendedTranslation3Enhancement, wide),
        (&ParsingEnhancement, wide),
        (&CompressionEnhancement, wide),
        (&MessageSecurity::<0>, true),
        (&MessageSecurity::<1>, true),
        (&MessageSecurity::<2>, true),
    ]
}

/// Returns the features for ESA/390.
pub(crate) fn esa390() -> Vec<DefaultFeature<Esa390>> {
    let mut features = modern(false);
    features
        .extend([(&PerformLockedOperation::<false> as _, true), (&Z_ARCHITECTURE_MODE as _, true)]);
    features
}

/// Returns the features for z/Architecture.
pub(crate) fn z_architecture() -> Vec<DefaultFeature<ZArch>> {
    let mut features = modern(true);
    features.extend([
        (&ZArchitecture as _, true),
        (&PerformLockedOperation::<true> as _, true),
        (&TranslationEnhancement1 as _, true),
        (&TranslationEnhancement2 as _, true),
        (&EnhancedTranslation1 as _, true),
        (&ConditionalStorageKey as _, true),
        (&SpaceNumberReuse as _, true),
        (&TracingLong as _, true),
        (&MoveWithOptionalSpecifications as _, true),
        (&IPTE_RANGE as _, true),
        (&LOCAL_PURGING as _, true),
        (&ACCESS_INDICATION as _, true),
        (&CompareSwapStore as _, true),
        (&CompareSwapStore2 as _, true),
        (&LongDisplacement as _, true),
        (&HexadecimalFloatIntegers as _, true),
        (&HexadecimalUnnormalized as _, true),
        (&FloatRegisterTransfer as _, true),
        (&BinaryFloatIntegers as _, true),
        (&FloatExtension as _, true),
        (&DecimalFloat as _, true),
        (&DecimalFloatIntegers as _, true),
        (&DecimalFloatZoned as _, true),
        (&DecimalFloatPacked as _, true),
        (&FloatSupportEnhancement as _, true),
        (&FloatOperation as _, true),
        (&StoreClockFast as _, true),
        (&SenseRunningStatus as _, true),
        (&ConfigurationTopology as _, true),
        (&ClockSteering as _, true),
        (&ExtractCpuTime as _, true),
        (&ProgramParameter as _, true),
        (&BreakingEventAddress as _, true),
        (&ResetReferenceBitsMultiple as _, true),
        (&InsertReferenceBitsMultiple as _, true),
        (&ExtendedImmediate as _, true),
        (&GeneralInstructionsExtension as _, true),
        (&DistinctOperands as _, true),
        (&HighWords as _, true),
        (&LoadStoreOnCondition as _, true),
        (&PopulationCount as _, true),
        (&InterlockedAccess1 as _, true),
        (&LoadStoreOnCondition2 as _, true),
        (&MiscellaneousExtensions1 as _, true),
        (&MiscellaneousExtensions2 as _, true),
        (&MiscellaneousExtensions3 as _, true),
        (&MiscellaneousExtensions4 as _, true),
        (&TransactionalExecution as _, true),
        (&ConstrainedTransactionalExecution as _, true),
        (&VectorFacility as _, true),
        (&VectorEnhancements1 as _, true),
        (&VectorEnhancements2 as _, true),
        (&VectorEnhancements3 as _, true),
        (&VectorPackedDecimal as _, true),
        (&VectorPackedDecimalEnhancements1 as _, true),
        (&VectorPackedDecimalEnhancements2 as _, true),
        (&VectorPackedDecimalEnhancements3 as _, true),
        (&NeuralNetworkAssist as _, true),
        (&MessageSecurity::<3> as _, true),
        (&MessageSecurity::<4> as _, true),
        (&MessageSecurity::<5> as _, true),
        (&QueueBufferState as _, true),
        (&ThinInterruption as _, true),
        (&VectorSummary as _, true),
    ]);
    features
}
