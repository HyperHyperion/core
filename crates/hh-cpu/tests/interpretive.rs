// SPDX-License-Identifier: QPL-1.0

//! Tests of the instruction `SIE`, which executes virtual machines.

mod support;

use hh_cpu::features::InterpretiveExecution;
use hh_cpu::format::Register;
use hh_cpu::{Arch, Esa390, Feature, FeatureSet, S370, ZArch};
use hh_storage::{KeyBlock, StorageKey};
use support::{Machine, running_psw, wait_psw};

/// The place of the state description.
const DESCRIPTOR: u64 = 0x3000;
/// The place in the address space of the host where the virtual machine starts.
const ORIGIN: u64 = 0x10_0000;
/// The address of the program in the virtual machine.
const PROGRAM: u64 = 0x4000;
/// The place of the segment table of the host. The page table follows.
const TABLES: u64 = 0x8000;
/// The program of the host. Register 1 has the address of the state description.
const SIE: &str = "B2141000";

/// The reasons of an interception.
mod reason {
    pub const INSTRUCTION: u8 = 4;
    pub const PROGRAM: u8 = 8;
    pub const BOTH: u8 = 12;
    pub const EXTERNAL_REQUEST: u8 = 16;
    pub const EXTERNAL: u8 = 20;
    pub const WAIT: u8 = 28;
    pub const INVALID: u8 = 32;
    pub const STOP: u8 = 40;
    pub const OPERATION: u8 = 44;
}

/// A host and its virtual machine.
struct Host<H: Arch> {
    machine: Machine<H>,
}

impl<H: Arch> Host<H> {
    /// Makes a host with a virtual machine of 1M. The pages of the host have a page table.
    ///
    /// - `G`: the architecture of the virtual machine.
    fn new<G: Arch>() -> Self {
        let mut machine = Machine::<H>::with_storage(&FeatureSet::default(), 0x40_0000);
        let is_long = H::PSW_SIZE == 16;
        // A segment table for 4M. Only the second segment has pages without a fixed frame.
        for segment in 0..4_u64 {
            let pages = TABLES + 0x1000 * (segment + 1);
            for page in 0..256 {
                let frame = (segment << 20) + page * 0x1000;
                if is_long {
                    machine.write(pages + 8 * page, &frame.to_be_bytes());
                } else {
                    machine.write(pages + 4 * page, &(frame as u32).to_be_bytes());
                }
            }
            if is_long {
                machine.write(TABLES + 8 * segment, &pages.to_be_bytes());
            } else {
                machine.write(TABLES + 4 * segment, &(pages as u32 | 0xF).to_be_bytes());
            }
        }
        let control = if is_long { 0 } else { 0x00B0_0000 };
        machine.cpu.set_control_register::<u64>(Register::new(0), control);
        machine.cpu.set_control_register::<u64>(Register::new(1), TABLES);
        machine.cpu.set_register::<u64>(Register::new(1), DESCRIPTOR);

        let host = Self { machine };
        if is_long {
            host.set(0x02, &[if G::PSW_SIZE == 16 { 0x08 } else { 0 }]);
            host.set(0x80, &ORIGIN.to_be_bytes());
            host.set(0x88, &ORIGIN.to_be_bytes());
        } else {
            host.set(0x03, &[if G::NAME == S370::NAME { 0x10 } else { 0x20 }]);
            host.set(0x08, &((ORIGIN >> 16) as u16).to_be_bytes());
            host.set(0x0A, &0x000F_u16.to_be_bytes());
            // The storage-key assist.
            host.set(0x60, &[0x80]);
        }
        host.set(0x28, &(1_u64 << 60).to_be_bytes());
        host.set(0x30, &u64::MAX.to_be_bytes());
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.set_control(0, 0);
        // The virtual machine does its program interruptions.
        host.write(G::PROGRAM.new, &wait_psw::<G>(0xD0));
        host
    }

    /// Writes a field of the state description.
    fn set(&self, offset: u64, bytes: &[u8]) {
        self.machine.write(DESCRIPTOR + offset, bytes);
    }

    /// Reads a field of the state description.
    fn get(&self, offset: u64, length: usize) -> Vec<u8> {
        self.machine.read(DESCRIPTOR + offset, length)
    }

    /// Writes the PSW of the virtual machine.
    fn set_psw(&self, psw: &[u8]) {
        self.set(if H::PSW_SIZE == 16 { 0x90 } else { 0x18 }, psw);
    }

    /// Returns the address in the PSW of the virtual machine.
    fn address(&self) -> u32 {
        // The last word of the PSW, which has 16 bytes only in z/Architecture.
        let is_wide = H::PSW_SIZE == 16;
        let has_long_psw = is_wide && self.get(0x02, 1)[0] & 8 != 0;
        let place = match (is_wide, has_long_psw) {
            (true, true) => 0x9C,
            (true, false) => 0x94,
            (false, _) => 0x1C,
        };
        u32::from_be_bytes(self.get(place, 4).try_into().unwrap()) & 0x00FF_FFFF
    }

    /// Sets a control register of the virtual machine.
    fn set_control(&self, number: u64, value: u64) {
        if H::PSW_SIZE == 16 {
            self.set(0x100 + 8 * number, &value.to_be_bytes());
        } else {
            self.set(0x80 + 4 * number, &(value as u32).to_be_bytes());
        }
    }

    /// Writes bytes in the main storage of the virtual machine.
    fn write(&self, address: u64, bytes: &[u8]) {
        self.machine.write(ORIGIN + address, bytes);
    }

    /// Writes the program of the virtual machine, as hexadecimal digits.
    fn program(&self, digits: &str) {
        self.machine.write_hex(ORIGIN + PROGRAM, digits);
    }

    /// Returns the place of the page-table entry of the host for a page of the virtual machine.
    fn page_entry(&self, address: u64) -> u64 {
        TABLES + 0x2000 + (address >> 12) * if H::PSW_SIZE == 16 { 8 } else { 4 }
    }

    /// Changes the last two bytes of a page-table entry of the host.
    fn set_page_bits(&self, address: u64, bits: u16) {
        let last = self.page_entry(address) + H::PSW_SIZE as u64 / 2 - 2;
        let old = u16::from_be_bytes(self.machine.read(last, 2).try_into().unwrap());
        self.machine.write(last, &(old & 0xF000 | bits).to_be_bytes());
    }

    /// Runs `SIE` one time. It returns the program interruption codes of the host, and the
    /// reason of the interception. The reason is FF if there is no interception.
    fn run(&mut self) -> (Vec<u16>, u8) {
        self.set(0x50, &[0xFF]);
        self.machine.run(SIE);
        let mut codes = self.machine.take_codes();
        if codes.last() == Some(&1) {
            // The operation exception after the program.
            codes.pop();
        }
        (codes, self.get(0x50, 1)[0])
    }

    /// Runs `SIE` one time, and examines that there is an interception.
    fn expect(&mut self, reason: u8) {
        assert_eq!(self.run(), (vec![], reason), "parameters {:02X?}", self.get(0x50, 16));
    }
}

/// Runs a generic test for each pair of a host and a virtual machine.
macro_rules! for_each_pair {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            generic::$name::<ZArch, ZArch>();
            generic::$name::<ZArch, Esa390>();
            generic::$name::<Esa390, Esa390>();
            generic::$name::<Esa390, S370>();
        }
    )*};
}

for_each_pair!(
    the_program_uses_its_own_storage,
    an_instruction_goes_to_the_host,
    the_wait_state_goes_to_the_host,
    a_supervisor_call_stays_in_the_virtual_machine,
    a_specification_exception_goes_to_the_host,
    other_exceptions_stay_in_the_virtual_machine,
    an_address_after_the_last_one_goes_to_the_host,
    a_host_page_fault_repeats_the_instruction,
    the_host_protects_a_page,
    the_host_gives_a_reason_to_stop,
    timers_cause_interruptions,
    the_keys_have_saved_bits,
    a_page_without_a_frame_has_a_key,
    an_unequal_comparison_goes_to_the_host,
    an_execute_instruction_is_visible,
);

mod generic {
    use super::*;

    pub fn the_program_uses_its_own_storage<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), 7);
        // L 2,PROGRAM+20; AR 2,3; ST 2,PROGRAM+24; STPX.
        host.program("05C0 5820C01E 1A23 5020C022 B2110000");
        host.write(PROGRAM + 0x20, &35_u32.to_be_bytes());
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.machine.read(ORIGIN + PROGRAM + 0x24, 4), 42_u32.to_be_bytes());
        assert_eq!(host.machine.gr(2), 42);
        // Register 12 is in the host CPU, and 14 and 15 are in the state description.
        assert_eq!(host.machine.gr(12) & 0x00FF_FFFF, PROGRAM as u32 + 2);
    }

    pub fn an_instruction_goes_to_the_host<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.program("B2110123");
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.get(0x51, 1), [0x80]);
        assert_eq!(host.get(0x56, 10), [0xB2, 0x11, 1, 0x23, 0, 0, 0, 0, 0, 0]);
        assert_eq!(host.address(), PROGRAM as u32 + 4);
    }

    pub fn the_wait_state_goes_to_the_host<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.set_psw(&wait_psw::<G>(0x1230));
        host.expect(reason::WAIT);
        assert_eq!(host.address(), 0x1230);
    }

    pub fn a_supervisor_call_stays_in_the_virtual_machine<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.write(G::SUPERVISOR_CALL.new, &wait_psw::<G>(0x770));
        host.program("0A11");
        host.expect(reason::WAIT);
        assert_eq!(host.address(), 0x770);
        assert_eq!(host.machine.read(ORIGIN + 0x88, 4), [0, 2, 0, 0x11]);

        // The host selects the call with this number.
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.set(0x40, &[0x20, 0, 0x11, 0]);
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.get(0x56, 2), [0x0A, 0x11]);
    }

    pub fn a_specification_exception_goes_to_the_host<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        // The even register is necessary.
        host.program("1D30");
        host.expect(reason::PROGRAM);
        assert_eq!(host.get(0x40 + 0x8C, 4), [0, 2, 0, 6]);
        assert_eq!(host.machine.read(ORIGIN + 0x8C, 4), [0; 4]);
    }

    pub fn other_exceptions_stay_in_the_virtual_machine<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        // DR 2,4 with a divisor of zero.
        host.program("1B44 1D24");
        host.expect(reason::WAIT);
        assert_eq!(host.machine.read(ORIGIN + 0x8C, 4), [0, 2, 0, 9]);
        host.program("0000");
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.expect(reason::WAIT);
        assert_eq!(host.machine.read(ORIGIN + 0x8C, 4), [0, 2, 0, 1]);

        // The host selects operation exceptions.
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.set(0x48, &[0x80]);
        host.expect(reason::OPERATION);
        assert_eq!(host.get(0x51, 1), [0x80]);
    }

    pub fn an_address_after_the_last_one_goes_to_the_host<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x10_0000);
        host.program("58203000");
        host.expect(reason::PROGRAM);
        assert_eq!(host.get(0x40 + 0x8C, 4), [0, 4, 0, 5]);
    }

    pub fn a_host_page_fault_repeats_the_instruction<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x5678);
        host.program("50203000 B2110000");
        host.set_page_bits(0x5000, 0x400);
        assert_eq!(host.run(), (vec![0x11], 0xFF));
        assert_eq!(host.address(), PROGRAM as u32);
        // The address is in the address space of the host.
        let (place, is_long) = (H::TRANSLATION_ADDRESS, H::PSW_SIZE == 16);
        let bytes = host.machine.read(place + if is_long { 4 } else { 0 }, 4);
        let address = u32::from_be_bytes(bytes.try_into().unwrap()) & 0x7FFF_F000;
        assert_eq!(address, ORIGIN as u32 + 0x5000);

        host.set_page_bits(0x5000, 0);
        host.expect(reason::INSTRUCTION);
    }

    pub fn the_host_protects_a_page<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x5678);
        host.program("58203000 50203000 B2110000");
        host.set_page_bits(0x5000, 0x200);
        host.expect(reason::PROGRAM);
        assert_eq!(host.get(0x40 + 0x8C, 4), [0, 4, 0, 4]);

        // The host program wants an interruption.
        host.set(0x61, &[0x02]);
        host.set_psw(&running_psw::<G>(PROGRAM));
        assert_eq!(host.run(), (vec![4], 0xFF));
        assert_eq!(host.address(), PROGRAM as u32 + 4);
    }

    pub fn the_host_gives_a_reason_to_stop<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.program("07FE");
        host.set(0, &[0x04]);
        host.expect(reason::STOP);
        // The PSW does not permit the interruption.
        host.set(0, &[0x01]);
        host.program("B2110000");
        host.expect(reason::INSTRUCTION);
        let mut psw = running_psw::<G>(PROGRAM);
        psw[0] |= 1;
        host.set_psw(&psw);
        host.expect(reason::EXTERNAL_REQUEST);
    }

    pub fn timers_cause_interruptions<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        let mut psw = running_psw::<G>(PROGRAM);
        psw[0] |= 1;
        host.set_psw(&psw);
        host.write(G::EXTERNAL.new, &wait_psw::<G>(0x660));
        host.set_control(0, 0x400);
        host.set(0x28, &u64::MAX.to_be_bytes());
        host.expect(reason::EXTERNAL);
        assert_eq!(host.get(0x40 + 0x86, 2), [0x10, 0x05]);
        assert_eq!(host.address(), PROGRAM as u32);

        // The virtual machine does its timer interruptions.
        host.set(0x01, &[0x02]);
        host.expect(reason::WAIT);
        assert_eq!(host.address(), 0x660);
        assert_eq!(host.machine.read(ORIGIN + 0x86, 2), [0x10, 0x05]);
    }

    /// Returns the instructions that insert, set and reset a key, for a block at register 3.
    fn key_instructions<G: Arch>() -> [&'static str; 3] {
        if G::NAME == S370::NAME {
            ["0943", "0853", "B2130000"]
        } else {
            ["B2290043", "B22B0053", "B22A0003"]
        }
    }

    pub fn the_keys_have_saved_bits<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        let [insert, set, reset] = key_instructions::<G>();
        let (frame, block) = (ORIGIN + 0x5000, KeyBlock::FourK);
        let status = host.page_entry(0x5000) + 256 * H::PSW_SIZE as u64 / 2;
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
        host.machine.cpu.set_register::<u32>(Register::new(5), 0x26);
        // The host sees the bits of the key before the change.
        host.machine.storage.keys().set(frame, block, StorageKey::new(0x14));
        host.program(&format!("{set} B2110000"));
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.machine.storage.keys().get(frame, block).bits(), 0x20);
        assert_eq!(host.machine.read(status, 2), [0x20, 0x46]);

        // The saved bits are in the key that the virtual machine sees.
        let is_basic = G::NAME == S370::NAME;
        host.program(&format!("{insert} B2110000"));
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.machine.gr(4) & 0xFF, 0x26);

        if is_basic {
            // `RRB` has the address in a different form.
            return;
        }
        host.machine.storage.keys().set(frame, block, StorageKey::new(0x26));
        host.program(&format!("{reset} B2110000"));
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.machine.storage.keys().get(frame, block).bits(), 0x22);
        assert_eq!(host.machine.read(status, 2), [0x20, 0x62]);
    }

    pub fn a_page_without_a_frame_has_a_key<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        let [insert, ..] = key_instructions::<G>();
        let status = host.page_entry(0x5000) + 256 * H::PSW_SIZE as u64 / 2;
        host.machine.write(status, &[0x38, 0x04]);
        host.set_page_bits(0x5000, 0x400);
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
        host.program(&format!("{insert} B2110000"));
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.machine.gr(4) & 0xFF, 0x3C);
        assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
    }

    pub fn an_unequal_comparison_goes_to_the_host<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
        host.machine.cpu.set_register::<u32>(Register::new(2), 9);
        host.program("BA253000 B2110000");
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
        host.machine.cpu.set_register::<u32>(Register::new(2), 9);
        host.set(0x48, &[0x04]);
        host.set_psw(&running_psw::<G>(PROGRAM));
        host.expect(reason::BOTH);
        assert_eq!(host.get(0x56, 4), [0xBA, 0x25, 0x30, 0]);
        assert_eq!(host.machine.gr(2), 0);
    }

    pub fn an_execute_instruction_is_visible<H: Arch, G: Arch>() {
        let mut host = Host::<H>::new::<G>();
        host.machine.cpu.set_register::<u32>(Register::new(3), PROGRAM as u32);
        host.machine.cpu.set_register::<u32>(Register::new(5), 0x12);
        host.set(0x40, &[0x80]);
        host.program("4450 3004 0A01");
        host.expect(reason::INSTRUCTION);
        assert_eq!(host.get(0x51, 1), [0x81]);
        assert_eq!(host.get(0x56, 4), [0x0A, 0x13, 0, 0]);
        assert_eq!(host.address(), PROGRAM as u32 + 4);
    }
}

/// A program cannot start a virtual machine in the problem state.
#[test]
fn the_instruction_is_privileged() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.machine.run_with(SIE, |psw| psw[1] |= 1);
    assert_eq!(host.machine.take_codes()[0], 2);
}

/// Errors in the state description have codes.
#[test]
fn errors_in_the_description_have_codes() {
    let errors: [(u64, &[u8], [u8; 2]); 6] = [
        (0x02, &[0x88], [0, 1]),
        (0x04, &[0x7F], [0, 0x10]),
        (0x64, &[0x70], [0, 0x34]),
        (0x88, &[0, 0, 0, 0, 0, 0, 0, 0], [0, 0x41]),
        (0x03, &[0x08], [0, 0x51]),
        (0x74, &[1], [0x10, 6]),
    ];
    for (place, bytes, code) in errors {
        let mut host = Host::<ZArch>::new::<ZArch>();
        host.set(place, bytes);
        host.expect(reason::INVALID);
        assert_eq!(host.get(0x56, 4), [1, 0x10, code[0], code[1]], "field {place:X}");
    }
}

/// The host has no frame for the prefix area.
#[test]
fn the_prefix_area_needs_frames() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.set_page_bits(0x1000, 0x400);
    host.expect(reason::INVALID);
    assert_eq!(host.get(0x56, 4), [1, 0x10, 0, 0x37]);
}

/// The two pages of the prefix area can have frames that are not adjacent.
#[test]
fn the_prefix_area_has_two_pages() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    // The second page is at 2 MB.
    host.machine.write(host.page_entry(0x1000), &0x20_0000_u64.to_be_bytes());
    host.program("1B44 1D24");
    host.expect(reason::WAIT);
    // The PSW for program interruptions was in the first page, and now has zeros.
    assert_eq!(host.machine.read(ORIGIN + 0x8C, 4), [0, 2, 0, 9]);
}

/// A preferred virtual machine uses the addresses of main storage.
#[test]
fn a_preferred_virtual_machine_uses_real_addresses() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.set(0x03, &[0x08]);
    host.set(0x80, &[0; 8]);
    host.set(0x04, &(ORIGIN as u32).to_be_bytes());
    host.machine.write_hex(0x6000, "58200024 B2110000");
    host.set_psw(&running_psw::<ZArch>(0x6000));
    // The prefix area of the virtual machine.
    host.write(0x24, &77_u32.to_be_bytes());
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.machine.gr(2), 77);
}

/// The facility list of the host is a mask.
#[test]
fn the_host_changes_the_facility_list() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.program("B2B05000 B2110000");
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0xB0]);

    host.machine.write(0x6000, &[0x80, 0, 0, 0, 0, 0, 0, 0]);
    host.set(0x1A0, &0x6000_u32.to_be_bytes());
    host.machine.cpu.set_register::<u32>(Register::new(5), 0x5000);
    host.set_psw(&running_psw::<ZArch>(PROGRAM));
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
    assert_eq!(host.machine.read(ORIGIN + 0x5000, 8), [0xE0, 0, 0, 0, 0, 0, 0, 0]);
}

/// A load of a control register causes an interception if its bit in the mask is on.
#[test]
fn the_host_selects_control_registers() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    // LCTLG 14,1,0(3) loads the registers 14, 15, 0 and 1.
    host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
    host.program("EBE13000002F B2110000");
    host.set(0x44, &[0x3F, 0xFC]);
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
    host.set_psw(&running_psw::<ZArch>(PROGRAM));
    host.set(0x44, &[0x80, 0]);
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 6), [0xEB, 0xE1, 0x30, 0, 0, 0x2F]);
}

/// An instruction that purges translation results uses the lock of the host.
#[test]
fn a_purge_uses_the_lock() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
    host.program("B9 8A 00 23 B2110000");
    host.machine.cpu.set_register::<u32>(Register::new(2), 0);
    host.set(0x64, &0x7000_u32.to_be_bytes());
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
    assert_eq!(host.machine.read(0x7000, 1), [0]);

    host.machine.write(0x7000, &[0x80]);
    host.set_psw(&running_psw::<ZArch>(PROGRAM));
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB9, 0x8A]);
    assert_eq!(host.machine.read(0x7000, 1), [0x80]);
}

/// The CPU tells one time that the topology changed.
#[test]
fn the_topology_has_a_change_bit() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.machine.cpu.set_register::<u64>(Register::new(3), 2);
    // PTF 3; IPM 4; PTF 3; IPM 5.
    host.program("B9A20030 B2220040 B9A20030 B2220050 B2110000");
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB9, 0xA2]);

    host.set(0x61, &[0x01]);
    host.set(0x64, &0x7000_u32.to_be_bytes());
    host.machine.write(0x7038, &[0x80]);
    host.set_psw(&running_psw::<ZArch>(PROGRAM));
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
    assert_eq!((host.machine.gr(4) >> 28, host.machine.gr(5) >> 28), (1, 0));
}

/// An interception ends a transaction, because the state description has no space for its
/// state.
#[test]
fn an_interception_aborts_a_transaction() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    host.set_control(0, 1 << 55);
    host.set(0x61, &[0x10]);
    host.machine.cpu.set_register::<u32>(Register::new(3), 0x5000);
    // TBEGIN 0,X'FF00'; BNZ to the STPX; store; the host has no frame.
    host.program("E5600000FF00 A7740006 50203000 B2F80000 B2110000");
    host.set_page_bits(0x5000, 0x400);
    assert_eq!(host.run(), (vec![0x11], 0xFF));
    assert_eq!(host.address(), PROGRAM as u32 + 6);
    host.expect(reason::INSTRUCTION);
    assert_eq!(host.get(0x56, 2), [0xB2, 0x11]);
}

/// The CPU waits for the timer of a virtual machine.
#[test]
fn the_cpu_waits_for_a_timer() {
    let mut host = Host::<ZArch>::new::<ZArch>();
    let mut psw = wait_psw::<ZArch>(0x1230);
    psw[0] |= 1;
    host.set_psw(&psw);
    host.write(ZArch::EXTERNAL.new, &wait_psw::<ZArch>(0x660));
    host.set(0x01, &[0x02]);
    host.set(0x4C, &[0x20]);
    host.set_control(0, 0x400);
    // Three milliseconds.
    host.set(0x28, &(3000_u64 << 12).to_be_bytes());
    host.expect(reason::WAIT);
    assert_eq!(host.address(), 0x660);
}

/// The interval timer of S/370 loses the time in which the virtual machine did not execute.
#[test]
fn the_interval_timer_loses_idle_time() {
    let mut host = Host::<Esa390>::new::<S370>();
    host.write(0x50, &0x7FFF_FF00_u32.to_be_bytes());
    // 33330 microseconds are 10 steps of bit 23.
    host.set(0x24, &(33_330_u32 << 12).to_be_bytes());
    host.program("B2110000");
    host.expect(reason::INSTRUCTION);
    let value = u32::from_be_bytes(host.machine.read(ORIGIN + 0x50, 4).try_into().unwrap());
    assert!((0x7FFF_F000..=0x7FFF_F500).contains(&value), "{value:X}");
}

/// The feature has a name, and the operator can turn it off.
#[test]
fn the_feature_can_be_off() {
    let name = Feature::<ZArch>::name(&InterpretiveExecution);
    let mut features = FeatureSet::<ZArch>::default();
    features.set(name, false).unwrap();
    let mut machine = Machine::with_features(&features);
    machine.run(SIE);
    assert_eq!(machine.take_codes(), [1]);
}
