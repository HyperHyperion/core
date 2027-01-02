// SPDX-License-Identifier: QPL-1.0
// SIE.C        (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2021
// DAT.H        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from sie.c and dat.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The connection from the CPU of a virtual machine to its host CPU.

use std::any::Any;
use std::cell::{Cell, RefCell};

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::program::{ProgramCode, Trap};
use crate::space::Space;
use crate::translation::PageEntry;

use super::descriptor::{Descriptor, PREFIX_FIELDS, field, long, mode, state};
use super::interception::{Control, Leave};

/// The functions of a host CPU that its virtual machine uses. The architectures of the two
/// CPUs can be different.
pub(super) trait HostCpu: Send {
    /// Changes a virtual address in the primary address space of the host into an absolute
    /// address. It does not examine storage keys.
    ///
    /// - `address`: the virtual address.
    /// - `access`: the type of access. The page protection of the host can prevent a store.
    fn locate(&mut self, address: u64, access: Access) -> Result<u64, Trap>;

    /// Returns the absolute address of the page-table entry for a virtual address, if there
    /// is a page table.
    ///
    /// - `address`: the virtual address, as in [`HostCpu::locate`].
    fn page_entry(&self, address: u64) -> Option<u64>;

    /// Returns the address and the access register of the last exception.
    fn exception_data(&self) -> (u64, u8);

    /// Returns true if the host CPU must do an order or an interruption.
    fn has_work(&self) -> bool;

    /// Deletes the saved results of address translation.
    fn purge(&mut self);

    /// Returns the size of an entry in the page tables.
    fn entry_size(&self) -> u64;

    /// Changes the box, so that the caller can get the CPU with its type again.
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

impl<H: PageEntry> HostCpu for Cpu<H> {
    fn locate(&mut self, address: u64, access: Access) -> Result<u64, Trap> {
        let at = Space::PRIMARY.at(address);
        let mapping = match self.map(at) {
            Ok(mapping) => mapping,
            Err(fault) => return Err(self.translation_exception(fault, at, Some(access))),
        };
        if access == Access::Store && mapping.is_protected() {
            return Err(self.protection_exception(at, &mapping, access));
        }
        self.absolute_in_storage(mapping.real, access)
    }

    fn page_entry(&self, address: u64) -> Option<u64> {
        H::page_entry(self, self.control[1], address).ok().map(|entry| entry.address)
    }

    fn exception_data(&self) -> (u64, u8) {
        (self.translation_address, self.access_identification)
    }

    fn has_work(&self) -> bool {
        self.port.has_order() || self.has_interruption()
    }

    fn purge(&mut self) {
        self.purge_after_request();
    }

    fn entry_size(&self) -> u64 {
        H::ENTRY_SIZE
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// The places of the main storage of a virtual machine.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extent {
    /// The address of the first byte in the address space of the host.
    pub origin: u64,
    /// The last absolute address of the virtual machine.
    pub last: u64,
    /// The absolute addresses are the addresses of main storage.
    pub is_preferred: bool,
}

/// The host of a virtual machine, as the CPU of the virtual machine sees it.
pub(crate) struct Host {
    /// A function of the CPU that does not change it also needs the host.
    cpu: RefCell<Box<dyn HostCpu>>,
    pub(super) descriptor: Descriptor,
    pub(super) extent: Extent,
    /// The places of the two 4K blocks of the prefix area in main storage. Only
    /// z/Architecture has the second block.
    prefix: [u64; 2],
    /// The reason to stop the execution of the virtual machine.
    leave: Cell<Option<Leave>>,
    /// The data about an interruption go to the state description.
    is_intercepting: Cell<bool>,
    /// The rules of the host caused the last exception.
    is_from_host: Cell<bool>,
}

impl Host {
    /// Makes the connection.
    ///
    /// - `cpu`: the host CPU.
    /// - `descriptor`: describes the virtual machine.
    /// - `extent`: the places of its main storage.
    /// - `prefix`: the places of its prefix area in main storage.
    pub(super) fn new(
        cpu: Box<dyn HostCpu>,
        descriptor: Descriptor,
        extent: Extent,
        prefix: [u64; 2],
    ) -> Self {
        Self {
            cpu: RefCell::new(cpu),
            descriptor,
            extent,
            prefix,
            leave: Cell::new(None),
            is_intercepting: Cell::new(false),
            is_from_host: Cell::new(false),
        }
    }

    /// Returns the host CPU after the virtual machine stopped.
    pub(super) fn into_cpu(self) -> Box<dyn HostCpu> {
        self.cpu.into_inner()
    }

    /// Requests that the CPU stops the execution of the virtual machine. It returns the value
    /// that the instruction must return as its error.
    ///
    /// - `reason`: the reason.
    pub fn leave(&self, reason: Leave) -> Trap {
        self.leave.set(Some(reason));
        ProgramCode::LEAVE.into()
    }

    /// Returns the reason, if the CPU must stop the execution of the virtual machine.
    pub fn reason(&self) -> Option<Leave> {
        self.leave.get()
    }

    /// Returns the place of an absolute address of the virtual machine in main storage.
    ///
    /// The exceptions have different results. The virtual machine does not see that the host
    /// has no frame for a page: the host does the interruption, and then repeats the
    /// instruction. All other exceptions are the same as if the virtual machine caused them.
    ///
    /// - `absolute`: the absolute address.
    /// - `access`: the type of access.
    pub fn locate(&self, absolute: u64, access: Access) -> Result<u64, Trap> {
        self.require_address(absolute)?;
        let result = self.cpu.borrow_mut().locate(self.extent.origin + absolute, access);
        result.map_err(|trap| {
            let is_for_host = match trap.code {
                ProgramCode::ADDRESSING => false,
                // The host can keep the pages protected until the first store.
                ProgramCode::PROTECTION => self.has(Control::HOST_PROTECTION),
                _ => true,
            };
            if is_for_host {
                return self.leave(Leave::HostException(trap));
            }
            self.is_from_host.set(true);
            trap
        })
    }

    /// Causes an exception if the virtual machine does not have an address. All addresses of
    /// a preferred virtual machine that need this function are too large.
    ///
    /// - `absolute`: the absolute address.
    pub(super) fn require_address(&self, absolute: u64) -> Result<(), Trap> {
        if absolute > self.extent.last || self.extent.is_preferred {
            return Err(ProgramCode::ADDRESSING.into());
        }
        Ok(())
    }

    /// Does the function of [`Host::locate`] for an instruction that continues if there is no
    /// page.
    ///
    /// - `absolute`: the absolute address.
    pub fn find(&self, absolute: u64) -> Option<u64> {
        self.cpu.borrow_mut().locate(self.extent.origin + absolute, Access::Fetch).ok()
    }

    /// Returns true if the host does not permit stores in a page.
    ///
    /// - `absolute`: an absolute address in the page.
    pub fn is_protected(&self, absolute: u64) -> bool {
        let address = self.extent.origin + absolute;
        !self.extent.is_preferred && self.cpu.borrow_mut().locate(address, Access::Store).is_err()
    }

    /// Returns the place of an address in the primary address space of the host.
    ///
    /// - `address`: the virtual address.
    pub fn locate_in_host(&self, address: u64) -> Option<u64> {
        self.cpu.borrow_mut().locate(address, Access::Store).ok()
    }

    /// Returns the place of the status-table entry of a page. The host keeps the storage key
    /// in it when the page has no frame. The status table is immediately after the page table.
    ///
    /// - `absolute`: an absolute address in the page.
    pub fn page_status(&self, absolute: u64) -> Option<u64> {
        const ENTRIES: u64 = 256;
        let cpu = self.cpu.borrow();
        Some(cpu.page_entry(self.extent.origin + absolute)? + ENTRIES * cpu.entry_size())
    }

    /// Returns the address and the access register of the last exception, if the rules of the
    /// host caused it.
    pub fn take_exception_data(&self) -> Option<(u64, u8)> {
        self.is_from_host.take().then(|| self.cpu.borrow().exception_data())
    }

    /// Returns true if the host CPU must do an order or an interruption.
    pub fn has_work(&self) -> bool {
        self.cpu.borrow().has_work()
    }

    /// Deletes the saved results of address translation in the host CPU. The prefix area can
    /// then be at a different place. Thus the CPU starts the virtual machine again.
    pub fn purge(&self) {
        self.cpu.borrow_mut().purge();
        if self.leave.get().is_none() {
            self.leave.set(Some(Leave::HostWork));
        }
    }

    /// Returns true if the host program set a control bit.
    ///
    /// - `control`: the bit.
    pub fn has(&self, control: Control) -> bool {
        self.descriptor.has(control.offset, control.mask)
    }

    /// Returns true if the virtual machine has an interval timer.
    pub fn has_interval_timer(&self) -> bool {
        !self.descriptor.has(field::MODE, mode::NO_INTERVAL_TIMER)
    }

    /// Returns true if an external interruption causes an interception. The data about it then
    /// go to the state description.
    pub fn intercepts_external(&self) -> bool {
        let is_intercepted = !self.descriptor.has(field::STATE, state::OWN_TIMERS)
            && !self.has(Control::EXTERNAL_ASSIST);
        self.is_intercepting.set(is_intercepted);
        is_intercepted
    }

    /// Selects the place for the data about a program interruption.
    ///
    /// - `is_intercepting`: true for the state description, and false for the prefix area.
    pub fn set_intercepting(&self, is_intercepting: bool) {
        self.is_intercepting.set(is_intercepting);
    }

    /// Returns the place in main storage for a field of the prefix area.
    ///
    /// - `offset`: the offset in the prefix area.
    pub fn prefix_place(&self, offset: u64) -> u64 {
        const BLOCK: u64 = 0x1000;
        /// The block for the data about an aborted transaction.
        const TRANSACTION_BLOCK: std::ops::Range<u64> = 0x1800..0x1900;

        if !self.is_intercepting.get() {
            return self.prefix[(offset / BLOCK) as usize & 1] + offset % BLOCK;
        }
        let fields = if self.descriptor.is_long() { 0x80..0xB4 } else { 0x80..0xA2 };
        if fields.contains(&offset) {
            return self.descriptor.at(PREFIX_FIELDS + offset);
        }
        if self.descriptor.is_long() && TRANSACTION_BLOCK.contains(&offset) {
            let block: u64 = self.descriptor.load(long::TRANSACTION_BLOCK);
            if block != 0 {
                return block + (offset - TRANSACTION_BLOCK.start);
            }
        }
        // The state description has no space for the field. The CPU ignores a store there.
        NOWHERE
    }
}

/// An address that main storage does not contain.
const NOWHERE: u64 = !0xFFFF;

impl<A: Arch> Cpu<A> {
    /// Returns true if the CPU can do a machine-check, an external or an input/output
    /// interruption now.
    pub(super) fn has_interruption(&self) -> bool {
        self.has_external()
            || self.has_machine_check()
            || self.channels().pending_classes() & A::input_output_mask(&self.psw, &self.control)
                != 0
    }
}
