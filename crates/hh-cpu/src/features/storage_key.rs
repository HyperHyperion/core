// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that read and change storage keys.

use hh_storage::{KeyBlock, StorageKey};

use super::handlers::{CONDITIONAL_KEY, KEY_MULTIPLE, insert_byte, update_key};
use crate::arch::{Arch, S370, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rr, Rre, RrfC, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{One, Two};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::translation::LARGE_SEGMENTS;

/// The instructions for 2K blocks, S/370 only.
#[derive(Clone, Copy, Debug)]
pub struct StorageKey2K;

impl Feature<S370> for StorageKey2K {
    fn name(&self) -> &'static str {
        "storage-key-2k"
    }

    fn install(&self, set: &mut Installer<S370>) {
        set.add(One(0x08), "SSK", set_storage_key);
        set.add(One(0x09), "ISK", insert_storage_key);
        set.add(Two(0xB213), "RRB", |cpu: &mut Cpu<S370>, op: S| {
            cpu.require_supervisor()?;
            reset_reference_bit(cpu, cpu.address(op.a2), KeyBlock::TwoK)
        });
    }
}

/// The instructions for 4K blocks.
#[derive(Clone, Copy, Debug)]
pub struct StorageKeyExtended;

impl<A: Arch> Feature<A> for StorageKeyExtended {
    fn name(&self) -> &'static str {
        "storage-key-extended"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB229), "ISKE", insert_storage_key_extended);
        set.add(Two(0xB22B), "SSKE", set_storage_key_extended);
        set.add(Two(0xB22A), "RRBE", |cpu: &mut Cpu<A>, op: Rre| {
            cpu.require_supervisor()?;
            reset_reference_bit(cpu, cpu.address_register(op.r2), KeyBlock::FourK)
        });
    }
}

/// The conditional-SSKE facility. The functions that set keys examine its facility bit.
#[derive(Clone, Copy, Debug)]
pub struct ConditionalStorageKey;

impl<A: Arch> Feature<A> for ConditionalStorageKey {
    fn name(&self) -> &'static str {
        "conditional-storage-key"
    }

    fn facilities(&self) -> &'static [u16] {
        &[CONDITIONAL_KEY]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["storage-key-extended"]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// The reset-reference-bits-multiple facility: the `RRBM` instruction.
#[derive(Clone, Copy, Debug)]
pub struct ResetReferenceBitsMultiple;

impl Feature<ZArch> for ResetReferenceBitsMultiple {
    fn name(&self) -> &'static str {
        "reset-reference-bits-multiple"
    }

    fn facilities(&self) -> &'static [u16] {
        &[66]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9AE), "RRBM", reference_bits::<true>);
    }
}

/// The insert-reference-bits-multiple facility: the `IRBM` instruction.
#[derive(Clone, Copy, Debug)]
pub struct InsertReferenceBitsMultiple;

impl Feature<ZArch> for InsertReferenceBitsMultiple {
    fn name(&self) -> &'static str {
        "insert-reference-bits-multiple"
    }

    fn facilities(&self) -> &'static [u16] {
        &[145]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9AC), "IRBM", reference_bits::<false>);
    }
}

/// `RRBM`, `IRBM`: puts the reference bits of 64 blocks of 4K into a register. The first
/// block has the leftmost bit. A block that main storage does not contain has the bit zero.
///
/// - `RESET`: true to set the reference bits of the blocks to zero.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` receives the bits. `r2` contains the absolute address of a
///   byte in the 64 blocks.
fn reference_bits<const RESET: bool>(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let (size, keys) = (cpu.storage().size(), cpu.storage().keys());
    let address = cpu.address_register(op.r2);
    if address >= size {
        return Err(ProgramCode::ADDRESSING.into());
    }
    let first = address & !0x3_FFFF;
    let bits = (0..64).map(|index| first + (index << 12)).fold(0, |bits: u64, block| {
        let is_set =
            block < size && keys.get(block, KeyBlock::FourK).bits() & StorageKey::REFERENCE != 0;
        if RESET && is_set {
            keys.reset_bits(block, KeyBlock::FourK, StorageKey::REFERENCE);
        }
        bits << 1 | u64::from(is_set)
    });
    cpu.set_register(op.r1, bits);
    Ok(())
}

/// Returns the absolute address of the block for `SSK` or `ISK`.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register with the real address. The low four bits must be
///   zero.
fn block_address(cpu: &Cpu<S370>, register: Register) -> Result<u64, Trap> {
    cpu.require_supervisor()?;
    let address: u64 = cpu.register(register);
    cpu.require_alignment(address, 16)?;
    cpu.absolute_in_storage(address & 0x00FF_F800)
}

/// `SSK`: replaces the key of a 2K block.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the key.
fn set_storage_key(cpu: &mut Cpu<S370>, op: Rr) -> Result<(), Trap> {
    let address = block_address(cpu, op.r2)?;
    let key = StorageKey::new(cpu.register(op.r1));
    cpu.storage().keys().set(address, KeyBlock::TwoK, key);
    Ok(())
}

/// `ISK`: inserts the key of a 2K block into a register. In BC mode, the
/// reference and change bits are zero.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` receives the key.
fn insert_storage_key(cpu: &mut Cpu<S370>, op: Rr) -> Result<(), Trap> {
    let address = block_address(cpu, op.r2)?;
    let mask = if cpu.psw.has_state(Psw::EXTENDED_CONTROL) { 0xFE } else { 0xF8 };
    let key = cpu.storage().keys().get(address, KeyBlock::TwoK).bits() & mask;
    cpu.set_register(op.r1, insert_byte(cpu.register::<u32>(op.r1), key.into()));
    Ok(())
}

/// `ISKE`: inserts the key of a 4K block into a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` receives the key. `r2` contains the real address.
fn insert_storage_key_extended<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let address = cpu.absolute_in_storage(cpu.address_register(op.r2))?;
    let key = cpu.storage().keys().get(address, KeyBlock::FourK).bits();
    cpu.set_register(op.r1, insert_byte(cpu.register::<u32>(op.r1), key.into()));
    Ok(())
}

/// `SSKE`: replaces the key of a 4K block, or of all blocks from an address to the end of
/// its segment.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the key. `r2` contains the address.
fn set_storage_key_extended<A: Arch>(cpu: &mut Cpu<A>, op: RrfC) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let mask = op.m3.number();
    let is_segment = mask & KEY_MULTIPLE != 0 && cpu.instructions().has_facility(LARGE_SEGMENTS);
    let key: u8 = cpu.register(op.r1);
    cpu.for_each_frame(op.r2, is_segment, |cpu, absolute| {
        if let Some((old, is_changed)) = update_key(cpu, absolute, key, mask) {
            let value: u32 = cpu.register(op.r1);
            cpu.set_register(op.r1, value & !0xFF00 | u32::from(old) << 8);
            cpu.psw.condition = if is_segment { 3 } else { is_changed.into() };
        }
        Ok(())
    })
}

/// Sets the reference bit of a key to zero. The condition code shows the
/// reference and change bits before the change.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `real`: the real address of the block.
/// - `block`: the size of the block.
fn reset_reference_bit<A: Arch>(cpu: &mut Cpu<A>, real: u64, block: KeyBlock) -> Result<(), Trap> {
    let address = cpu.absolute_in_storage(real)?;
    let keys = cpu.storage().keys();
    let old = keys.get(address, block).bits();
    keys.reset_bits(address, block, StorageKey::REFERENCE);
    let referenced = u8::from(old & StorageKey::REFERENCE != 0);
    let changed = u8::from(old & StorageKey::CHANGE != 0);
    cpu.psw.condition = referenced << 1 | changed;
    Ok(())
}
