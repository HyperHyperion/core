// SPDX-License-Identifier: QPL-1.0

//! A machine with translation tables, for tests that use address spaces.

use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_processor::Exit;

use super::Machine;

pub const WAIT: Exit = Exit::Wait { interruptible: false };

/// The segment table of the primary address space. Its page table follows at 1000.
pub const PRIMARY: u64 = 0x8000;
/// The segment table of the secondary address space.
pub const SECONDARY: u64 = 0xA000;
/// The first virtual page that the tests use. The pages before it contain the program.
pub const DATA: u64 = 0xC000;

/// The bits of byte 2 of the PSW that select an address space.
pub const SECONDARY_MODE: u8 = 0x80;
pub const ACCESS_REGISTER_MODE: u8 = 0x40;
pub const HOME_MODE: u8 = 0xC0;

/// Makes the translation tables of an architecture.
pub trait Tables: Arch + Sized {
    /// The value of control register 0. It selects pages of 4K, and permits `SAC`.
    const CONTROL: u64;
    /// The bits that make a page-table entry invalid, and that prevent stores.
    const INVALID: u64;
    const PROTECTED: u64;
    /// The length of a page-table entry.
    const ENTRY: usize;

    /// Makes a segment-table entry, and the designation of a table with one entry.
    ///
    /// - `segments`, `pages`: the addresses of the tables.
    fn segment(segments: u64, pages: u64) -> (Vec<u8>, u64);

    /// Returns the page-table entry for a page frame.
    ///
    /// - `frame`: the address of the page frame, and the bits above.
    fn page(frame: u64) -> Vec<u8> {
        frame.to_be_bytes()[8 - Self::ENTRY..].to_vec()
    }
}

impl Tables for S370 {
    const CONTROL: u64 = 0x0480_0000;
    const INVALID: u64 = 0x800;
    const PROTECTED: u64 = 0;
    const ENTRY: usize = 2;

    fn segment(segments: u64, pages: u64) -> (Vec<u8>, u64) {
        ((0xF000_0000 | pages as u32).to_be_bytes().to_vec(), segments)
    }

    fn page(frame: u64) -> Vec<u8> {
        ((frame >> 8) as u16).to_be_bytes().to_vec()
    }
}

impl Tables for Esa390 {
    const CONTROL: u64 = 0x04B1_0000;
    const INVALID: u64 = 0x400;
    const PROTECTED: u64 = 0x200;
    const ENTRY: usize = 4;

    fn segment(segments: u64, pages: u64) -> (Vec<u8>, u64) {
        ((pages as u32 | 0xF).to_be_bytes().to_vec(), segments)
    }
}

impl Tables for ZArch {
    const CONTROL: u64 = 0x0401_0000;
    const INVALID: u64 = 0x400;
    const PROTECTED: u64 = 0x200;
    const ENTRY: usize = 8;

    fn segment(segments: u64, pages: u64) -> (Vec<u8>, u64) {
        (pages.to_be_bytes().to_vec(), segments)
    }
}

/// Sets a page-table entry.
///
/// - `machine`: the machine.
/// - `space`: the address of the segment table.
/// - `page`: the virtual address.
/// - `frame`: the real address, and more bits of the entry.
pub fn set_page<A: Tables>(machine: &Machine<A>, space: u64, page: u64, frame: u64) {
    let entry = space + 0x1000 + (page >> 12) * A::ENTRY as u64;
    machine.write(entry, &A::page(frame));
}

/// Makes a machine with two address spaces. Virtual addresses are equal to real
/// addresses in the primary space. In the secondary space, the pages C000 and D000
/// change places.
pub fn machine<A: Tables>() -> Machine<A> {
    let mut machine = Machine::<A>::new();
    machine.cpu.set_control_register(Register::new(0), A::CONTROL);
    for (space, control) in [(PRIMARY, 1), (SECONDARY, 7), (PRIMARY, 13)] {
        // The z/Architecture segment table has more entries, and all others are invalid.
        machine.write(space, &[0xFF; 0x800]);
        let (segment, designation) = A::segment(space, space + 0x1000);
        machine.write(space, &segment);
        machine.cpu.set_control_register(Register::new(control), designation);
        for page in (0..0x1_0000).step_by(0x1000) {
            set_page(&machine, space, page, page);
        }
    }
    set_page(&machine, SECONDARY, DATA, DATA + 0x1000);
    set_page(&machine, SECONDARY, DATA + 0x1000, DATA);
    machine.write_hex(DATA, "0000 C000");
    machine.write_hex(DATA + 0x1000, "0000 D000");
    machine.cpu.set_register(Register::new(9), DATA);
    machine
}

/// Runs a program with address translation.
///
/// - `machine`: the machine.
/// - `space`: byte 2 of the PSW.
/// - `program`: the instructions, as hexadecimal digits.
pub fn run<A: Arch>(machine: &mut Machine<A>, space: u8, program: &str) -> Vec<u16> {
    let exit = machine.run_with(program, |psw| {
        psw[0] |= 4;
        psw[2] = space;
    });
    assert_eq!(exit, WAIT);
    let mut codes = machine.take_codes();
    // The operation exception at the end of the program.
    if codes.last() == Some(&1) {
        codes.pop();
    }
    codes
}

/// Runs a generic test for the three architectures.
macro_rules! for_each_architecture {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            generic::$name::<S370>();
            generic::$name::<Esa390>();
            generic::$name::<ZArch>();
        }
    )*};
}

pub(crate) use for_each_architecture;
