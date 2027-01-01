// SPDX-License-Identifier: QPL-1.0

//! Tests of expanded storage.

mod support;

use std::sync::Arc;

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, ZArch};
use hh_storage::{ExpandedBlock, ExpandedStorage, KeyBlock, StorageKey};
use support::tables::*;
use support::{Machine, tables};

/// The size of a page.
const PAGE: u64 = 0x1000;
/// The bits of a page-table entry: the key does not apply, the page is in expanded storage,
/// and the lock.
const NO_KEY: u64 = 0x800;
const EXPANDED: u64 = 0x100;
const LOCKED: u64 = 1;
/// The bits of a page-table entry that tell that a program read and changed a page.
const REFERENCE: u8 = 4;
const CHANGE: u8 = 2;

/// Adds three blocks of expanded storage. Each byte of a block is `E0` plus its number.
fn add_blocks<A: Arch>(machine: &Machine<A>) -> Arc<ExpandedStorage> {
    let storage = Arc::new(ExpandedStorage::new(3 * PAGE).unwrap());
    for block in 0..3 {
        storage.write(block, &[0xE0 + block as u8; _]).unwrap();
    }
    machine.cpu.system().set_expanded_storage(Some(Arc::clone(&storage)));
    storage
}

/// Returns a block of expanded storage.
fn block(storage: &ExpandedStorage, number: u64) -> ExpandedBlock {
    let mut bytes = [0; _];
    storage.read(number, &mut bytes).unwrap();
    bytes
}

/// Copies blocks with real addresses.
fn blocks_move_to_and_from_main_storage<A: Arch>() {
    let mut machine = Machine::<A>::new();
    machine.cpu.set_register(Register::new(5), 0x2345_u32);
    machine.cpu.set_register(Register::new(6), 2_u32);
    // PGIN 5,6; IPM 1. There is no expanded storage.
    machine.run("B22E 0056 B222 0010");
    assert_eq!(machine.gr(1) >> 28, 3);

    let storage = add_blocks(&machine);
    // The storage key has no effect, but the CPU records the access.
    machine.storage.keys().set(0x2000, KeyBlock::FourK, StorageKey::new(0xF8));
    machine.run_with("B22E 0056 B222 0010", |psw| psw[1] |= 0x10);
    assert_eq!(machine.gr(1) >> 28, 0);
    assert_eq!(machine.read(0x2000, PAGE as usize), [0xE2; PAGE as usize]);
    assert_eq!(machine.read(0x3000, 1), [0]);
    assert_eq!(machine.storage.keys().get(0x2000, KeyBlock::FourK).bits(), 0xFE);

    // PGOUT 5,6; IPM 1
    machine.write(0x2000, &[0x77; PAGE as usize]);
    machine.cpu.set_register(Register::new(6), 1_u32);
    machine.run("B22F 0056 B222 0010");
    assert_eq!((machine.gr(1) >> 28, block(&storage, 1)), (0, [0x77; _]));
    machine.cpu.set_register(Register::new(6), 3_u32);
    machine.run("B22F 0056 B222 0010");
    assert_eq!(machine.gr(1) >> 28, 3);

    machine.take_codes();
    machine.cpu.set_register(Register::new(6), 0_u32);
    for program in ["B22E 0056", "B22F 0056", "B259 0056"] {
        machine.run_with(program, |psw| psw[1] |= 1);
        assert_eq!(machine.take_codes(), [2], "{program}");
    }
}

/// The virtual address of the first operand of `MVPG`, and of the second.
const TO: u64 = DATA + 2 * PAGE;
const FROM: u64 = DATA;
/// LA 0,100; MVPG 5,6; IPM 1. The option selects a condition code.
const MOVE: &str = "4100 0100 B254 0056 B222 0010";

/// Makes a machine with expanded storage and the operands of `MVPG` in registers 5 and 6.
fn machine<A: Tables>() -> (Machine<A>, Arc<ExpandedStorage>) {
    let mut machine = tables::machine::<A>();
    let storage = add_blocks(&machine);
    machine.cpu.set_register(Register::new(5), TO as u32);
    machine.cpu.set_register(Register::new(6), FROM as u32);
    machine.write(FROM, &[0xAA; PAGE as usize]);
    (machine, storage)
}

/// Puts a page in expanded storage.
///
/// - `block`: the number of the block.
/// - `bits`: more bits for the page-table entry.
/// - `key`: the storage key.
fn expand<A: Tables>(machine: &Machine<A>, page: u64, block: u64, bits: u64, key: u8) {
    set_page(machine, PRIMARY, page, block << 12 | A::INVALID | EXPANDED | bits);
    let index = page >> 12;
    let key_place = if A::ENTRY == 8 { 2048 + index * 8 } else { 1024 + index * 12 };
    machine.write(PRIMARY + PAGE + key_place, &[key]);
}

/// Returns the last byte of a page-table entry.
fn entry_bits<A: Tables>(machine: &Machine<A>, page: u64) -> u8 {
    machine.read(PRIMARY + PAGE + ((page >> 12) + 1) * A::ENTRY as u64 - 1, 1)[0]
}

/// Runs `MVPG` with the option for a condition code, and returns this code.
fn run_move<A: Tables>(machine: &mut Machine<A>) -> u32 {
    machine.cpu.purge_lookaside();
    assert_eq!(run(machine, 0, MOVE), []);
    machine.gr(1) >> 28
}

/// Copies a page to and from expanded storage with `MVPG`.
fn move_page_uses_expanded_storage<A: Tables>() {
    let (mut machine, storage) = machine::<A>();
    expand(&machine, TO, 1, 0, 0);
    assert_eq!(run_move(&mut machine), 0);
    assert_eq!(block(&storage, 1), [0xAA; _]);
    assert_eq!(entry_bits(&machine, TO), REFERENCE | CHANGE);

    set_page(&machine, PRIMARY, TO, TO);
    expand(&machine, FROM, 2, 0, 0);
    assert_eq!(run_move(&mut machine), 0);
    assert_eq!(machine.read(TO, PAGE as usize), [0xE2; PAGE as usize]);
    assert_eq!(entry_bits(&machine, FROM), REFERENCE);

    // The two pages are in expanded storage.
    expand(&machine, TO, 1, 0, 0);
    assert_eq!(run_move(&mut machine), 1);
    // The bit for expanded storage is zero. IESBE 7,5
    machine.cpu.set_register(Register::new(7), (PRIMARY + PAGE) as u32);
    machine.run("B259 0075");
    machine.take_codes();
    assert_eq!(run_move(&mut machine), 1);
    set_page(&machine, PRIMARY, TO, TO);
    machine.cpu.set_register(Register::new(5), FROM as u32);
    machine.run("B259 0075");
    machine.take_codes();
    assert_eq!(run_move(&mut machine), 2);
}

/// Moves pages that the program cannot use.
fn a_page_can_be_not_available<A: Tables>() {
    for (page, block, bits) in [(TO, 1, LOCKED), (TO, 3, 0), (FROM, 1, LOCKED), (FROM, 3, 0)] {
        let (mut machine, _) = machine::<A>();
        expand(&machine, page, block, bits, 0);
        assert_eq!(run_move(&mut machine), 1);
        // Without the option, there is an exception. LA 0,0; MVPG 5,6
        assert_eq!(run(&mut machine, 0, "4100 0000 B254 0056"), [0x11]);
        assert_eq!(machine.read(0xA2, 1), [0x56]);
    }
    // The program will use the page soon. LA 0,300; MVPG 5,6; IPM 1
    let (mut machine, _) = machine::<A>();
    expand(&machine, TO, 1, 0, 0);
    assert_eq!(run(&mut machine, 0, "4100 0300 B254 0056 B222 0010"), []);
    assert_eq!(machine.gr(1) >> 28, 1);
}

/// Examines the protection of pages in expanded storage.
fn expanded_storage_has_protection<A: Tables>() {
    // The page, more bits of its entry, its key, and the program interruption code. The
    // access key is 2.
    for (page, bits, key, code) in [
        (TO, 0, 0x20, None),
        (TO, 0, 0x30, Some(4)),
        (TO, NO_KEY, 0x30, None),
        (TO, A::PROTECTED, 0x20, Some(4)),
        (FROM, 0, 0x30, None),
        (FROM, 0, 0x38, Some(4)),
        (FROM, 0, 0x28, None),
        (FROM, NO_KEY, 0x38, None),
        (FROM, A::PROTECTED, 0x20, None),
    ] {
        let (mut machine, _) = machine::<A>();
        expand(&machine, page, 1, bits, key);
        machine.storage.keys().set(TO, KeyBlock::FourK, StorageKey::new(0x20));
        machine.run_with("B254 0056", |psw| {
            psw[0] |= 4;
            psw[1] |= 0x20;
        });
        let codes = [code.unwrap_or(1)];
        assert_eq!(machine.take_codes(), codes, "{page:X} {bits:X} {key:X}");
        let is_changed = entry_bits(&machine, page) & REFERENCE != 0;
        assert_eq!(is_changed, code.is_none());
    }
}

/// Runs a generic test for the two architectures with expanded storage.
macro_rules! for_two_architectures {
    ($($name:ident),+ $(,)?) => {
        mod esa390 {
            $(#[test] fn $name() { super::$name::<super::Esa390>(); })+
        }
        mod z {
            $(#[test] fn $name() { super::$name::<super::ZArch>(); })+
        }
    };
}

for_two_architectures!(
    blocks_move_to_and_from_main_storage,
    move_page_uses_expanded_storage,
    a_page_can_be_not_available,
    expanded_storage_has_protection,
);
