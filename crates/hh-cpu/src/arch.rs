// SPDX-License-Identifier: QPL-1.0
// ESA390.H     (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from esa390.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The differences between the architectures that the interpreter core must know.

use std::fmt::Debug;

use hh_storage::KeyBlock;

use crate::feature::Feature;
use crate::features;
use crate::psw::{InvalidPsw, Psw};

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
    /// True if the architecture has the interval timer.
    const HAS_INTERVAL_TIMER: bool = false;
    /// The place where `MONITOR CALL` stores the monitor code.
    const MONITOR_CODE: u64;
    /// The place where a protection exception stores the address, if the
    /// architecture has suppression on protection.
    const PROTECTED_ADDRESS: Option<u64>;
    /// The place where a program interruption stores the breaking-event address.
    const BREAKING_EVENT: Option<u64>;
    /// The control register 0 bits for the protection functions that the
    /// architecture has.
    const PROTECTION_CONTROLS: u64;
    /// The address bits that can be one in the locations that low-address
    /// protection protects.
    const LOW_ADDRESSES: u64 = 0x1FF;
    /// The control registers that are not zero after an initial reset.
    const RESET_CONTROLS: &'static [(usize, u64)] = &[RESET_CR0, RESET_CR14];

    /// Returns all features for this architecture that this crate contains.
    fn features() -> Vec<DefaultFeature<Self>>;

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
    /// The mask for the clock-comparator interruption.
    pub const CLOCK_COMPARATOR: u64 = 0x0800;
    /// The mask for the CPU-timer interruption.
    pub const CPU_TIMER: u64 = 0x0400;
    /// The mask for the interval-timer interruption.
    pub const INTERVAL_TIMER: u64 = 0x0080;
    /// Low-address protection.
    pub const LOW_ADDRESS: u64 = 0x1000_0000;
    /// Fetch-protection override.
    pub const FETCH_OVERRIDE: u64 = 0x0200_0000;
    /// Storage-protection override.
    pub const STORAGE_OVERRIDE: u64 = 0x0100_0000;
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
    const HAS_INTERVAL_TIMER: bool = true;
    const MONITOR_CODE: u64 = 0x9C;
    const PROTECTED_ADDRESS: Option<u64> = None;
    const BREAKING_EVENT: Option<u64> = None;
    const PROTECTION_CONTROLS: u64 = Cr0::LOW_ADDRESS;
    // All channel masks are on, and the machine-check logout is at address 512.
    const RESET_CONTROLS: &'static [(usize, u64)] =
        &[RESET_CR0, (2, 0xFFFF_FFFF), RESET_CR14, (15, 512)];

    fn features() -> Vec<DefaultFeature<Self>> {
        features::s370()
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
    const MONITOR_CODE: u64 = S370::MONITOR_CODE;
    const PROTECTED_ADDRESS: Option<u64> = Some(0x90);
    const BREAKING_EVENT: Option<u64> = None;
    const PROTECTION_CONTROLS: u64 = Cr0::LOW_ADDRESS | Cr0::FETCH_OVERRIDE | Cr0::STORAGE_OVERRIDE;

    fn features() -> Vec<DefaultFeature<Self>> {
        features::esa390()
    }

    fn decode_psw(bytes: &[u8; 16]) -> (Psw, Result<(), InvalidPsw>) {
        Psw::from_8_bytes(short(bytes), 0xC0, true)
    }

    fn encode_psw(psw: &Psw, _length: u8, bytes: &mut [u8; 16]) {
        bytes[..8].copy_from_slice(&psw.to_8_bytes());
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
    const MONITOR_CODE: u64 = 0xB0;
    const PROTECTED_ADDRESS: Option<u64> = Some(0xA8);
    const BREAKING_EVENT: Option<u64> = Some(0x110);
    const PROTECTION_CONTROLS: u64 = Esa390::PROTECTION_CONTROLS;
    // Addresses 0 to 511 and 4096 to 4607.
    const LOW_ADDRESSES: u64 = 0x11FF;

    fn features() -> Vec<DefaultFeature<Self>> {
        features::z_architecture()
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
}
