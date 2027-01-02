// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The differences between the architectures that the interpreter core must know.

use std::fmt::Debug;

use hh_channel::ChannelMode;
use hh_storage::KeyBlock;

use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::features;
use crate::linkage_stack::NewEntry;
use crate::program::{ProgramCode, Trap};
use crate::program_event::Cr9;
use crate::psw::{InvalidPsw, Psw};
use crate::tracing::TraceControls;
use crate::translation::{self, Fault, Page};

/// The places of the old and new PSW of one interruption class, as offsets in
/// the prefix area.
#[derive(Clone, Copy, Debug)]
pub struct PswSlots {
    /// The place where the CPU stores the current PSW.
    pub old: u64,
    /// The place from which the CPU loads the new PSW.
    pub new: u64,
}

/// A feature, and whether it is on when the operator does not select features.
pub type DefaultFeature<A> = (&'static dyn Feature<A>, bool);

/// A mainframe architecture.
///
/// An architecture contains only data and PSW formats. Its instructions come
/// from [`Feature`]s.
pub trait Arch: Copy + Debug + Send + Sync + 'static {
    /// The name that the operator sees.
    const NAME: &'static str;
    /// The block that one storage key controls.
    const KEY_BLOCK: KeyBlock;
    /// The number of bytes in the prefix area.
    const PREFIX_SIZE: u64;
    /// The number of bytes in a PSW.
    const PSW_SIZE: usize;
    /// True if a program can select the 31-bit address mode.
    const HAS_31_BIT_MODE: bool = true;
    /// The PSWs of the restart interruption.
    const RESTART: PswSlots;
    /// The PSWs of the supervisor-call interruption.
    const SUPERVISOR_CALL: PswSlots;
    /// The PSWs of the program interruption.
    const PROGRAM: PswSlots;
    /// The PSWs of the external interruption.
    const EXTERNAL: PswSlots;
    /// The PSWs of the machine-check interruption.
    const MACHINE_CHECK: PswSlots = PswSlots { old: 0x30, new: 0x70 };
    /// The PSWs of the input/output interruption.
    const INPUT_OUTPUT: PswSlots;
    /// The type of the channels.
    const CHANNELS: ChannelMode;
    /// True if the architecture has the interval timer.
    const HAS_INTERVAL_TIMER: bool = false;
    /// The place where `MONITOR CALL` stores the monitor code.
    const MONITOR_CODE: u64;
    /// The place where a program interruption stores the translation-exception
    /// identification. It is the address for an exception of address translation.
    const TRANSLATION_ADDRESS: u64;
    /// True if a protection exception also stores the address.
    const HAS_SUPPRESSION_ON_PROTECTION: bool = true;
    /// The bits of a segment-table designation that contain the address of the table.
    const TABLE_ORIGIN: u64;
    /// The bits of a segment-table designation that make the address space private.
    const PRIVATE_SPACE: u64 = 0;
    /// True if the architecture has access registers and the home address space.
    const HAS_HOME_SPACE: bool = true;
    /// The bit of the designation of the primary or the home space that requests an
    /// interruption for a change to or from the home space.
    const SPACE_SWITCH_EVENT: u64;
    /// True if a program can use all 16 floating-point registers, and false if it has only
    /// registers 0, 2, 4 and 6.
    const HAS_ALL_FLOAT_REGISTERS: bool = true;
    /// The place where a program interruption stores the breaking-event address.
    const BREAKING_EVENT: Option<u64>;
    /// The control register 0 bits for the protection functions that the
    /// architecture has.
    const PROTECTION_CONTROLS: u64;
    /// The fields of control register 12 that control the trace table.
    const TRACING: TraceControls;
    /// The address bits that can be one in the locations that low-address
    /// protection protects.
    const LOW_ADDRESSES: u64 = 0x1FF;
    /// The bits of control register 9 that program-event recording uses.
    const EVENT_CONTROLS: u32;
    /// The bits of an address that program-event recording compares.
    const EVENT_ADDRESSES: u64;
    /// True if a change of a general register can be an event.
    const HAS_REGISTER_EVENTS: bool = false;
    /// The control registers that are not zero after an initial reset.
    const RESET_CONTROLS: &'static [(usize, u64)] = &[RESET_CR0, RESET_CR14];

    /// Returns all features for this architecture that this crate contains.
    fn features() -> Vec<DefaultFeature<Self>>;

    /// Reads the translation tables in main storage.
    ///
    /// - `cpu`: the CPU.
    /// - `designation`: the segment-table designation, or the address-space-control
    ///   element.
    /// - `block`: the virtual address of a block.
    fn walk(cpu: &Cpu<Self>, designation: u64, block: u64) -> Result<Page, Fault>;

    /// Finds the bit that makes a page-table entry invalid. It returns the real address of
    /// the byte that contains the bit, and the bit.
    ///
    /// - `control`: control register 0. It selects the format of the tables.
    /// - `table`: the address of the page table, as a segment-table entry contains it.
    /// - `address`: a virtual address in the page.
    fn invalid_page_bit(control: u64, table: u64, address: u64) -> Result<(u64, u8), ProgramCode>;

    /// Returns true if programs can use access lists and the linkage stack. The entries
    /// of some tables are then longer.
    ///
    /// - `control`: control register 0.
    fn has_address_space_function(_control: u64) -> bool {
        Self::HAS_HOME_SPACE
    }

    /// Returns the designation of the address space that an entry of the ASN second
    /// table describes.
    ///
    /// - `words`: the entry.
    fn designation_of(words: &[u32; 16]) -> u64 {
        words[2].into()
    }

    /// Puts the state of the program on the linkage stack. Only an architecture with
    /// [`Arch::has_address_space_function`] has a stack.
    ///
    /// - `cpu`: the CPU.
    /// - `entry`: the data that the CPU registers do not contain.
    fn push_entry(_cpu: &mut Cpu<Self>, _entry: &NewEntry) -> Result<(), Trap> {
        Err(ProgramCode::SPECIAL_OPERATION.into())
    }

    /// Returns the designation of the linkage table in an entry of the ASN second table.
    ///
    /// - `words`: the entry.
    fn linkage_table_of(words: &[u32; 16]) -> u32 {
        words[3]
    }

    /// Returns true if bits are one in an entry of the ASN second table that must be
    /// zero.
    ///
    /// - `words`: the entry.
    /// - `control`: control register 0.
    fn has_reserved_bits(_words: &[u32; 16], _control: u64) -> bool {
        false
    }

    /// Reads a PSW. The result contains the PSW also if it is not valid.
    ///
    /// - `bytes`: the PSW in storage format. The function uses the first
    ///   [`Arch::PSW_SIZE`] bytes.
    fn decode_psw(bytes: &[u8; 16]) -> (Psw, Result<(), InvalidPsw>);

    /// Reads the 8-byte PSW that the instruction `LPSW` loads.
    ///
    /// - `bytes`: the PSW in storage format.
    fn decode_short_psw(bytes: &[u8; 8]) -> (Psw, Result<(), InvalidPsw>) {
        let mut all = [0; 16];
        all[..8].copy_from_slice(bytes);
        Self::decode_psw(&all)
    }

    /// Writes a PSW in storage format.
    ///
    /// - `psw`: the PSW.
    /// - `length`: the length of the last instruction, in bytes.
    /// - `bytes`: the function changes the first [`Arch::PSW_SIZE`] bytes.
    fn encode_psw(psw: &Psw, length: u8, bytes: &mut [u8; 16]);

    /// Returns true if an interruption stores its code in the prefix area. In
    /// BC mode, the old PSW contains the code.
    ///
    /// - `psw`: the current PSW.
    fn stores_interruption_code(_psw: &Psw) -> bool {
        true
    }

    /// Returns true if an interruption can end a wait state.
    ///
    /// - `psw`: the current PSW.
    fn is_interruptible(psw: &Psw) -> bool {
        psw.system_mask & 0x03 != 0 || psw.has_state(Psw::MACHINE_CHECK)
    }

    /// Returns one bit for each class of input/output interruptions that the CPU permits.
    /// Class 0 is the first bit.
    ///
    /// - `psw`: the current PSW.
    /// - `control`: the control registers.
    fn input_output_mask(psw: &Psw, control: &[u64; 16]) -> u32 {
        if psw.system_mask & Psw::INPUT_OUTPUT != 0 { control[6] as u32 } else { 0 }
    }

    /// Returns true if the PSW turns on dynamic address translation.
    ///
    /// - `psw`: the current PSW.
    fn translates(psw: &Psw) -> bool {
        psw.system_mask & Psw::DAT != 0
    }
}

/// External interruptions from the interval timer, the interrupt key and an
/// external signal are on.
const RESET_CR0: (usize, u64) = (0, 0xE0);
/// Check stop, synchronous logout and external damage are on.
const RESET_CR14: (usize, u64) = (14, 0xC200_0000);

/// Bits of control register 0.
pub struct Cr0;

impl Cr0 {
    /// The `SSM` instruction is not permitted.
    pub const SSM_SUPPRESSION: u64 = 0x4000_0000;
    /// A program in the problem state can read the PSW key.
    pub const EXTRACTION_AUTHORITY: u64 = 0x0800_0000;
    /// The mask for the emergency-signal interruption.
    pub const EMERGENCY_SIGNAL: u64 = 0x4000;
    /// The mask for the external-call interruption.
    pub const EXTERNAL_CALL: u64 = 0x2000;
    /// The mask for the clock-comparator interruption.
    pub const CLOCK_COMPARATOR: u64 = 0x0800;
    /// The mask for the CPU-timer interruption.
    pub const CPU_TIMER: u64 = 0x0400;
    /// Permits interruptions from the service processor.
    pub const SERVICE_SIGNAL: u64 = 0x0200;
    /// The mask for the interval-timer interruption.
    pub const INTERVAL_TIMER: u64 = 0x0080;
    /// The mask for the interruption of the interrupt key.
    pub const INTERRUPT_KEY: u64 = 0x0040;
    /// Low-address protection.
    pub const LOW_ADDRESS: u64 = 0x1000_0000;
    /// Fetch-protection override.
    pub const FETCH_OVERRIDE: u64 = 0x0200_0000;
    /// Storage-protection override.
    pub const STORAGE_OVERRIDE: u64 = 0x0100_0000;
    /// `TRACE` uses a fast clock (z/Architecture only).
    pub const FAST_TRACE_CLOCK: u64 = 0x8000_0000;
    /// The program can use the secondary address space.
    pub const SECONDARY_SPACE: u64 = 0x0400_0000;
    /// The sizes of segments and pages (not z/Architecture).
    pub const TRANSLATION_FORMAT: u64 = 0x00F8_0000;
    /// Enhanced address translation (z/Architecture only).
    pub const ENHANCED_TRANSLATION: u64 = 0x0080_0000;
    /// The number of an address space also has an instance number (z/Architecture only).
    pub const SPACE_NUMBER_REUSE: u64 = 0x0008_0000;
    /// The program can use transactions (z/Architecture only).
    pub const TRANSACTIONS: u64 = 1 << 55;
    /// The program can use all 16 floating-point registers.
    pub const ALL_FLOAT_REGISTERS: u64 = 0x0004_0000;
    /// The program can use the vector registers (z/Architecture only).
    pub const VECTOR: u64 = 0x0002_0000;
    /// Access lists and the linkage stack. In z/Architecture they are always on.
    pub const ADDRESS_SPACE_FUNCTION: u64 = 0x0001_0000;
}

/// Returns the first eight bytes of a PSW buffer.
///
/// - `bytes`: the buffer.
fn short(bytes: &[u8; 16]) -> &[u8; 8] {
    bytes.first_chunk().expect("the buffer has 16 bytes")
}

/// S/370, with the extended-control and the basic-control mode.
#[derive(Clone, Copy, Debug)]
pub struct S370;

impl Arch for S370 {
    const NAME: &'static str = "S/370";
    const HAS_31_BIT_MODE: bool = false;
    const KEY_BLOCK: KeyBlock = KeyBlock::TwoK;
    const PREFIX_SIZE: u64 = 0x1000;
    const PSW_SIZE: usize = 8;
    const RESTART: PswSlots = PswSlots { old: 0x08, new: 0x00 };
    const SUPERVISOR_CALL: PswSlots = PswSlots { old: 0x20, new: 0x60 };
    const PROGRAM: PswSlots = PswSlots { old: 0x28, new: 0x68 };
    const EXTERNAL: PswSlots = PswSlots { old: 0x18, new: 0x58 };
    const INPUT_OUTPUT: PswSlots = PswSlots { old: 0x38, new: 0x78 };
    const CHANNELS: ChannelMode = ChannelMode::System370;
    const HAS_INTERVAL_TIMER: bool = true;
    const MONITOR_CODE: u64 = 0x9C;
    const TRANSLATION_ADDRESS: u64 = 0x90;
    const HAS_SUPPRESSION_ON_PROTECTION: bool = false;
    const TABLE_ORIGIN: u64 = 0x00FF_FFC0;
    const HAS_HOME_SPACE: bool = false;
    const HAS_ALL_FLOAT_REGISTERS: bool = false;
    const SPACE_SWITCH_EVENT: u64 = 0x01;
    const BREAKING_EVENT: Option<u64> = None;
    const PROTECTION_CONTROLS: u64 = Cr0::LOW_ADDRESS;
    // All channel masks are on, and the machine-check logout is at address 512.
    const RESET_CONTROLS: &'static [(usize, u64)] =
        &[RESET_CR0, (2, 0xFFFF_FFFF), RESET_CR14, (15, 512)];
    const TRACING: TraceControls = TraceControls::NONE;
    const EVENT_CONTROLS: u32 =
        Cr9::BRANCH | Cr9::FETCH | Cr9::STORE | Cr9::REGISTER | Cr9::REGISTERS;
    const EVENT_ADDRESSES: u64 = 0x00FF_FFFF;
    const HAS_REGISTER_EVENTS: bool = true;

    fn features() -> Vec<DefaultFeature<Self>> {
        features::s370()
    }

    fn has_reserved_bits(words: &[u32; 16], _control: u64) -> bool {
        words[0] & 3 != 0 || words[1] & 0x0F != 0
    }

    fn walk(cpu: &Cpu<Self>, designation: u64, block: u64) -> Result<Page, Fault> {
        translation::walk_s370(cpu, designation, block)
    }

    fn invalid_page_bit(control: u64, table: u64, address: u64) -> Result<(u64, u8), ProgramCode> {
        translation::invalid_page_bit_s370(control, table, address)
    }

    fn decode_psw(bytes: &[u8; 16]) -> (Psw, Result<(), InvalidPsw>) {
        if bytes[1] & Psw::EXTENDED_CONTROL == 0 {
            (Psw::from_basic_control(short(bytes)), Ok(()))
        } else {
            // The dual-address-space facility uses bit 16.
            Psw::from_8_bytes(short(bytes), 0x80, false)
        }
    }

    fn encode_psw(psw: &Psw, length: u8, bytes: &mut [u8; 16]) {
        bytes[..8].copy_from_slice(&if psw.has_state(Psw::EXTENDED_CONTROL) {
            psw.to_8_bytes()
        } else {
            psw.to_basic_control(length)
        });
    }

    fn stores_interruption_code(psw: &Psw) -> bool {
        psw.has_state(Psw::EXTENDED_CONTROL)
    }

    fn is_interruptible(psw: &Psw) -> bool {
        // In BC mode, all bits of the system mask are channel or external masks.
        let mask = if psw.has_state(Psw::EXTENDED_CONTROL) { 0x03 } else { 0xFF };
        psw.system_mask & mask != 0 || psw.has_state(Psw::MACHINE_CHECK)
    }

    fn input_output_mask(psw: &Psw, control: &[u64; 16]) -> u32 {
        // In BC mode, channels 0 to 5 have a bit in the system mask. The other channels have
        // one bit together, and also a bit in control register 2.
        const OWN_BITS: u32 = 0xFC00_0000;
        let mask = if psw.system_mask & Psw::INPUT_OUTPUT != 0 { control[2] as u32 } else { 0 };
        if psw.has_state(Psw::EXTENDED_CONTROL) {
            mask
        } else {
            u32::from(psw.system_mask) << 24 & OWN_BITS | mask & !OWN_BITS
        }
    }

    fn translates(psw: &Psw) -> bool {
        psw.has_state(Psw::EXTENDED_CONTROL) && psw.system_mask & Psw::DAT != 0
    }
}

/// ESA/390.
#[derive(Clone, Copy, Debug)]
pub struct Esa390;

impl Arch for Esa390 {
    const NAME: &'static str = "ESA/390";
    const KEY_BLOCK: KeyBlock = KeyBlock::FourK;
    const PREFIX_SIZE: u64 = 0x1000;
    const PSW_SIZE: usize = 8;
    const RESTART: PswSlots = S370::RESTART;
    const SUPERVISOR_CALL: PswSlots = S370::SUPERVISOR_CALL;
    const PROGRAM: PswSlots = S370::PROGRAM;
    const EXTERNAL: PswSlots = S370::EXTERNAL;
    const INPUT_OUTPUT: PswSlots = S370::INPUT_OUTPUT;
    const CHANNELS: ChannelMode = ChannelMode::Esa390;
    const MONITOR_CODE: u64 = S370::MONITOR_CODE;
    const TRANSLATION_ADDRESS: u64 = 0x90;
    const TABLE_ORIGIN: u64 = 0x7FFF_F000;
    const SPACE_SWITCH_EVENT: u64 = 0x8000_0000;
    const EVENT_CONTROLS: u32 = Cr9::BRANCH
        | Cr9::FETCH
        | Cr9::STORE
        | Cr9::REAL_STORE
        | Cr9::BRANCH_INTO_AREA
        | Cr9::STORE_IN_SPACE;
    const EVENT_ADDRESSES: u64 = 0x7FFF_FFFF;
    const PRIVATE_SPACE: u64 = 0x100;
    const BREAKING_EVENT: Option<u64> = None;
    const PROTECTION_CONTROLS: u64 = Cr0::LOW_ADDRESS | Cr0::FETCH_OVERRIDE | Cr0::STORAGE_OVERRIDE;
    const TRACING: TraceControls =
        TraceControls { branch: 0x8000_0000, mode: 0, space: 2, explicit: 1, address: 0x7FFF_FFFC };

    fn features() -> Vec<DefaultFeature<Self>> {
        features::esa390()
    }

    fn walk(cpu: &Cpu<Self>, designation: u64, block: u64) -> Result<Page, Fault> {
        translation::walk_esa390(cpu, designation, block)
    }

    fn invalid_page_bit(control: u64, table: u64, address: u64) -> Result<(u64, u8), ProgramCode> {
        translation::invalid_page_bit_esa390(control, table, address)
    }

    fn has_address_space_function(control: u64) -> bool {
        control & Cr0::ADDRESS_SPACE_FUNCTION != 0
    }

    fn has_reserved_bits(words: &[u32; 16], control: u64) -> bool {
        // Bit 31 of word 0 tells that the space is the base space of a subspace group.
        words[0] & 2 != 0
            || words[1] & 0x0F != 0
            || words[0] & 1 != 0 && control & Cr0::ADDRESS_SPACE_FUNCTION == 0
    }

    fn decode_psw(bytes: &[u8; 16]) -> (Psw, Result<(), InvalidPsw>) {
        Psw::from_8_bytes(short(bytes), 0xC0, true)
    }

    fn encode_psw(psw: &Psw, _length: u8, bytes: &mut [u8; 16]) {
        bytes[..8].copy_from_slice(&psw.to_8_bytes());
    }

    fn push_entry(cpu: &mut Cpu<Self>, entry: &NewEntry) -> Result<(), Trap> {
        cpu.push_on_stack(entry)
    }
}

/// z/Architecture.
#[derive(Clone, Copy, Debug)]
pub struct ZArch;

impl Arch for ZArch {
    const NAME: &'static str = "z/Arch";
    const KEY_BLOCK: KeyBlock = KeyBlock::FourK;
    const PREFIX_SIZE: u64 = 0x2000;
    const PSW_SIZE: usize = 16;
    const RESTART: PswSlots = PswSlots { old: 0x120, new: 0x1A0 };
    const SUPERVISOR_CALL: PswSlots = PswSlots { old: 0x140, new: 0x1C0 };
    const PROGRAM: PswSlots = PswSlots { old: 0x150, new: 0x1D0 };
    const EXTERNAL: PswSlots = PswSlots { old: 0x130, new: 0x1B0 };
    const MACHINE_CHECK: PswSlots = PswSlots { old: 0x160, new: 0x1E0 };
    const INPUT_OUTPUT: PswSlots = PswSlots { old: 0x170, new: 0x1F0 };
    const CHANNELS: ChannelMode = ChannelMode::ZArchitecture;
    const MONITOR_CODE: u64 = 0xB0;
    const EVENT_CONTROLS: u32 = Esa390::EVENT_CONTROLS
        | Cr9::KEY
        | Cr9::ZERO_ADDRESS
        | Cr9::TRANSACTION_END
        | Cr9::NULLIFY
        | Cr9::SUPPRESS;
    const EVENT_ADDRESSES: u64 = u64::MAX;
    const TRANSLATION_ADDRESS: u64 = 0xA8;
    const TABLE_ORIGIN: u64 = !0xFFF;
    const SPACE_SWITCH_EVENT: u64 = 0x40;
    // The private bit, or a real space.
    const PRIVATE_SPACE: u64 = 0x120;
    const BREAKING_EVENT: Option<u64> = Some(0x110);
    const PROTECTION_CONTROLS: u64 = Esa390::PROTECTION_CONTROLS;
    // Addresses 0 to 511 and 4096 to 4607.
    const LOW_ADDRESSES: u64 = 0x11FF;
    const TRACING: TraceControls = TraceControls {
        branch: 1 << 63,
        mode: 1 << 62,
        space: 2,
        explicit: 1,
        address: 0x3FFF_FFFF_FFFF_FFFC,
    };

    fn features() -> Vec<DefaultFeature<Self>> {
        features::z_architecture()
    }

    fn walk(cpu: &Cpu<Self>, designation: u64, block: u64) -> Result<Page, Fault> {
        translation::walk_z(cpu, designation, block)
    }

    fn invalid_page_bit(_control: u64, table: u64, address: u64) -> Result<(u64, u8), ProgramCode> {
        let entry = (table & !0x7FF) + (address >> 12 & 0xFF) * 8;
        Ok((entry + 6, 0x04))
    }

    fn designation_of(words: &[u32; 16]) -> u64 {
        u64::from(words[2]) << 32 | u64::from(words[3])
    }

    fn linkage_table_of(words: &[u32; 16]) -> u32 {
        words[6]
    }

    fn decode_psw(bytes: &[u8; 16]) -> (Psw, Result<(), InvalidPsw>) {
        Psw::from_16_bytes(bytes)
    }

    fn decode_short_psw(bytes: &[u8; 8]) -> (Psw, Result<(), InvalidPsw>) {
        Psw::from_short(bytes)
    }

    fn encode_psw(psw: &Psw, _length: u8, bytes: &mut [u8; 16]) {
        *bytes = psw.to_16_bytes();
    }

    fn push_entry(cpu: &mut Cpu<Self>, entry: &NewEntry) -> Result<(), Trap> {
        cpu.push_on_stack(entry)
    }
}
