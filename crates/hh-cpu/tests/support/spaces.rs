// SPDX-License-Identifier: QPL-1.0

//! A machine with address-space numbers, an entry table and a linkage stack.

use hh_cpu::format::Register;

use super::Machine;
use super::tables::{PRIMARY, SECONDARY, Tables, machine};

/// The ASN first table. It contains the address of the ASN second table.
pub const FIRST_TABLE: u64 = 0x2000;
pub const SECOND_TABLE: u64 = 0x3000;
pub const AUTHORITY_TABLE: u64 = 0x3800;
pub const LINKAGE_TABLE: u64 = 0x4000;
pub const ENTRY_TABLE: u64 = 0x5000;
/// The dispatchable-unit control table.
pub const UNIT: u64 = 0x5800;
/// The first and the second section of the linkage stack.
pub const STACK: u64 = 0x6000;
pub const NEXT_STACK: u64 = 0x6F80;
/// The address of the programs that the tests call.
pub const CALLED: u64 = 0x400;

/// The entry-table options for a call with the linkage stack.
pub const STACKING: u32 = 0x8000_0000;
pub const IS_64_BIT: u32 = 0x4000_0000;

/// Returns the address of an entry of the ASN second table.
///
/// - `number`: the address-space number.
pub fn space_entry<A: Tables>(number: u64) -> u64 {
    SECOND_TABLE + number * if A::NAME == "S/370" { 16 } else { 64 }
}

/// Writes consecutive words.
pub fn write_words<A: Tables>(machine: &Machine<A>, address: u64, words: &[u32]) {
    for (word, address) in words.iter().zip((address..).step_by(4)) {
        machine.write(address, &word.to_be_bytes());
    }
}

/// Adds the bit that selects the largest address mode to an address in a register.
pub fn with_mode<A: Tables>(address: u64) -> u64 {
    match A::NAME {
        "S/370" => address,
        "ESA/390" => address | 0x8000_0000,
        _ => address | 1,
    }
}

/// Makes the entry with a number in the entry table.
///
/// - `index`: the number. All calls start at [`CALLED`] in the supervisor state.
/// - `space`: the address-space number.
/// - `options`: the options. They do not exist in S/370.
pub fn set_entry<A: Tables>(machine: &Machine<A>, index: u64, space: u32, options: u32) {
    let authority = 0x8000_0000 | space;
    let address = CALLED as u32;
    let entry = space_entry::<A>(space.into()) as u32;
    match A::NAME {
        "S/370" => {
            write_words(machine, ENTRY_TABLE + 16 * index, &[authority, address, 0x77, 0]);
        }
        "ESA/390" => {
            let words = [authority, address | 0x8000_0000, 0x77, 0, options, entry, 0, 0];
            write_words(machine, ENTRY_TABLE + 32 * index, &words);
        }
        _ => {
            let words = [0, address, authority, 0, options | IS_64_BIT, entry, 0, 0x77];
            write_words(machine, ENTRY_TABLE + 32 * index, &words);
        }
    }
}

/// Makes a machine with two address spaces that have the numbers 1 and 2. The first is the
/// primary and the home space, and the second is the secondary space.
pub fn spaces<A: Tables>() -> Machine<A> {
    let mut machine = machine::<A>();
    write_words(&machine, FIRST_TABLE, &[SECOND_TABLE as u32]);
    machine.write(AUTHORITY_TABLE, &[0xFF; 4]);
    for (number, segments) in [(1, PRIMARY), (2, SECONDARY)] {
        let (_, designation) = A::segment(segments, segments + 0x1000);
        let (high, low) = ((designation >> 32) as u32, designation as u32);
        let linkage = 0x8000_0000 | LINKAGE_TABLE as u32;
        let entry = match A::NAME {
            "S/370" => vec![AUTHORITY_TABLE as u32, 0, low, linkage],
            "ESA/390" => vec![AUTHORITY_TABLE as u32, 0, low, linkage, 0, 7],
            _ => vec![AUTHORITY_TABLE as u32, 0, high, low, 0, 7, linkage],
        };
        write_words(&machine, space_entry::<A>(number), &entry);
    }
    write_words(&machine, LINKAGE_TABLE, &[ENTRY_TABLE as u32]);
    write_words(&machine, UNIT, &[space_entry::<A>(1) as u32]);
    let linkage =
        if A::NAME == "S/370" { 0x8000_0000 | LINKAGE_TABLE } else { space_entry::<A>(1) };
    let controls = [
        (2, UNIT),
        (3, 0xFFFF_0002),
        (4, 1),
        (5, linkage),
        (14, 0x8_0000 | FIRST_TABLE >> 12),
        (15, STACK + 8),
    ];
    for (register, value) in controls {
        machine.cpu.set_control_register(Register::new(register), value);
    }
    machine
}

/// Makes a linkage stack. The first section has space for one entry, and the entry in the
/// second section is in two pages.
///
/// - `machine`: the machine.
pub fn add_stack<A: Tables>(machine: &Machine<A>) {
    let (entry, base, valid): (u32, u32, u64) =
        if A::PSW_SIZE == 16 { (296, 8, 1) } else { (168, 0, 0x8000_0000) };
    let header = (base | 1) << 24;
    write_words(machine, STACK, &[0, 0, header | entry, 0]);
    let trailer = STACK + 16 + u64::from(entry);
    machine.write(trailer, &((NEXT_STACK + 8) | valid).to_be_bytes());
    write_words(machine, NEXT_STACK, &[0, 0, header | entry, 0]);
}
