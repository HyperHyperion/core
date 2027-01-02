// SPDX-License-Identifier: QPL-1.0
// SIE.C        (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2021
// SIE.H        (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from sie.c and sie.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Interpretive execution: the instruction `SIE`, which executes a virtual machine.
//!
//! The host program, such as z/VM or the KVM part of Linux, describes a virtual machine in a
//! [`Descriptor`]. `SIE` then executes the programs of the virtual machine until an event
//! needs the host program. Such an event is an interception.
//!
//! The virtual machine has its own [`Cpu`]. Its architecture can be different from the
//! architecture of the host. Its absolute addresses are virtual addresses of the host. Thus
//! the CPU of the virtual machine has a [`Host`], which contains the host CPU and translates
//! the addresses. [`Cpu::limit`] is zero for such a CPU, so that the CPU asks the host only
//! after a comparison that each access does in all cases.

mod descriptor;
mod guest_key;
mod host;
mod interception;

use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use hh_processor::Processor;

use crate::access::Access;
use crate::arch::{Arch, Cr0, Esa390, S370, ZArch};
use crate::cpu::{Cpu, POLL_INTERVAL};
use crate::feature::{Feature, FeatureSet};
use crate::format::S;
use crate::instruction_set::Opcode::Two;
use crate::instruction_set::{Installer, InstructionSet};
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::transaction::Abort;
use crate::translation::PageEntry;

use descriptor::{Descriptor, field, long, machine, mode, request, short, state, status};
use host::{Extent, HostCpu};
use interception::{Control, add_rules};

pub(crate) use host::Host;
pub(crate) use interception::{Guarded, Leave};

/// The maximum number of instructions of a virtual machine before the host CPU can do other
/// work.
const BUDGET: u64 = 64 * POLL_INTERVAL;
/// The longest time that the CPU waits for a timer of a virtual machine before it examines
/// the requests of the host.
const LONGEST_WAIT: Duration = Duration::from_millis(1);

/// The interpretive-execution facility: the instruction `SIE`.
#[derive(Clone, Copy, Debug)]
pub struct InterpretiveExecution;

impl<A: PageEntry> Feature<A> for InterpretiveExecution {
    fn name(&self) -> &'static str {
        "interpretive-execution"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB214), "SIE", start_interpretive_execution);
    }
}

/// An error in a state description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Invalid(u16);

impl Invalid {
    /// The facility list is not in main storage.
    const FACILITIES: Self = Self(0x0000);
    /// The architecture is not correct.
    const MODE: Self = Self(0x0001);
    /// The prefix area is after the last address.
    const PREFIX: Self = Self(0x0010);
    /// The system control area is not in main storage.
    const CONTROL_AREA: Self = Self(0x0034);
    /// The host has no frame for the prefix area.
    const PREFIX_FRAME: Self = Self(0x0037);
    /// The first address is after the last address.
    const ORIGIN: Self = Self(0x0041);
    /// The first address of a preferred virtual machine is not zero.
    const PREFERRED_ORIGIN: Self = Self(0x0051);
    /// There is no place for the saved reference and change bits.
    const SAVED_BITS: Self = Self(0x0067);
    /// The CPU does not have the function that the zone needs.
    const ZONE: Self = Self(0x1006);

    /// Returns the data for the host program. An error found before the virtual machine
    /// starts has the first byte 1 and the second byte 16.
    fn parameters(self) -> [u8; 10] {
        let [high, low] = self.0.to_be_bytes();
        [0x01, 0x10, high, low, 0, 0, 0, 0, 0, 0]
    }
}

/// The CPUs of virtual machines. A host CPU keeps them, because it starts a virtual machine
/// again and again.
pub(crate) struct Guests<A: Arch> {
    /// Takes the place of the host CPU while the virtual machine has the host CPU.
    stand_in: Box<Cpu<A>>,
    /// One CPU for each architecture that a virtual machine used.
    cpus: Vec<Box<dyn Any + Send>>,
}

impl<A: Arch> Guests<A> {
    /// Makes the group without CPUs for virtual machines.
    ///
    /// - `cpu`: the host CPU.
    fn new(cpu: &Cpu<A>) -> Self {
        let stand_in = Cpu::new(
            Arc::clone(&cpu.storage),
            Arc::clone(&cpu.clock),
            Arc::new(InstructionSet::empty()),
        );
        Self { stand_in: Box::new(stand_in), cpus: Vec::new() }
    }

    /// Returns a CPU for an architecture. The caller puts it back after the use.
    ///
    /// - `G`: the architecture of the virtual machine.
    /// - `cpu`: the host CPU.
    fn take<G: Arch>(&mut self, cpu: &Cpu<A>) -> Box<Cpu<G>> {
        match self.cpus.iter().position(|guest| guest.is::<Cpu<G>>()) {
            Some(index) => {
                self.cpus.swap_remove(index).downcast().expect("the search examined the type")
            }
            None => Box::new(Cpu::new(
                Arc::clone(&cpu.storage),
                Arc::clone(&cpu.clock),
                Arc::new(instructions_for_guest(cpu.instructions())),
            )),
        }
    }
}

/// Returns the instructions of a virtual machine. It has the same features as its host, if
/// its architecture has them.
///
/// - `instructions`: the instructions of the host.
fn instructions_for_guest<A: Arch, G: Arch>(instructions: &InstructionSet<A>) -> InstructionSet<G> {
    let host = FeatureSet::<A>::default();
    let mut features = FeatureSet::<G>::default();
    for (name, _) in host.iter() {
        // The architecture of the virtual machine can be without the feature.
        let _ = features.set(name, instructions.has_feature(name));
    }
    let mut set = features.build().unwrap_or_else(|_| {
        // The operator changed a feature that other features of this architecture need.
        FeatureSet::default().build().expect("the usual features fit together")
    });
    add_rules(&mut set);
    set
}

/// `SIE`: executes the virtual machine that a state description describes.
///
/// - `cpu`: the host CPU.
/// - `op`: the operand is the absolute address of the state description.
fn start_interpretive_execution<A: PageEntry>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let is_long = A::PSW_SIZE == 16;
    let (address, size) = (cpu.address(op.a2), Descriptor::size(is_long));
    cpu.require_alignment(address, size)?;
    let area = address & !(A::PREFIX_SIZE - 1);
    if area == 0 || area == cpu.prefix {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if address.checked_add(size).is_none_or(|end| end > cpu.storage.size()) {
        return Err(ProgramCode::ADDRESSING.into());
    }
    let descriptor = Descriptor::new(&cpu.storage, address, is_long);
    descriptor.record_change();
    descriptor.store(field::LAST_CPU, cpu.cpu_address());

    let result = match mode_of(&descriptor) {
        Some(Mode::S370) => interpret::<A, S370>(cpu, &descriptor),
        Some(Mode::Esa390) => interpret::<A, Esa390>(cpu, &descriptor),
        Some(Mode::ZArch) => interpret::<A, ZArch>(cpu, &descriptor),
        None => Ok(Err(Invalid::MODE)),
    }?;
    if let Err(invalid) = result {
        /// The reason is an error in the state description.
        const INVALID: u8 = 32;
        descriptor.store(field::REASON, INVALID);
        descriptor.store(field::STATUS, 0u8);
        descriptor.store_bytes(field::PARAMETERS, &invalid.parameters());
    }
    Ok(())
}

/// The architectures of virtual machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    S370,
    Esa390,
    ZArch,
}

/// Returns the architecture of a virtual machine, or `None` if it is not correct.
///
/// - `descriptor`: the state description.
fn mode_of(descriptor: &Descriptor) -> Option<Mode> {
    if descriptor.is_long() {
        let is_long = descriptor.has(field::MACHINE, machine::Z_ARCHITECTURE);
        return Some(if is_long { Mode::ZArch } else { Mode::Esa390 });
    }
    if descriptor.has(field::MODE, mode::S370) {
        Some(Mode::S370)
    } else {
        descriptor.has(field::MODE, mode::ESA390).then_some(Mode::Esa390)
    }
}

/// Returns the places of the main storage of a virtual machine.
///
/// - `descriptor`: the state description.
fn extent_of(descriptor: &Descriptor) -> Result<Extent, Invalid> {
    /// The long form has the addresses in units of 1M.
    const UNIT: u64 = 1 << 20;
    let is_preferred = descriptor.has(field::MODE, mode::PREFERRED);
    let (origin, last) = if descriptor.is_long() {
        let origin = descriptor.load::<u64>(long::ORIGIN) & !(UNIT - 1);
        let end = descriptor.load::<u64>(long::LAST) | (UNIT - 1);
        (origin, end.checked_sub(origin).ok_or(Invalid::ORIGIN)?)
    } else {
        let origin = u64::from(descriptor.load::<u16>(short::ORIGIN)) << 16;
        (origin, u64::from(descriptor.load::<u16>(short::LAST)) << 16 | 0xFFFF)
    };
    if is_preferred && origin != 0 {
        return Err(Invalid::PREFERRED_ORIGIN);
    }
    Ok(Extent { origin, last, is_preferred })
}

/// Examines the fields that do not depend on the main storage of the virtual machine.
///
/// - `cpu`: the host CPU.
/// - `descriptor`: the state description.
/// - `extent`: the places of the main storage.
fn examine<A: Arch>(cpu: &Cpu<A>, descriptor: &Descriptor, extent: Extent) -> Result<(), Invalid> {
    let size = cpu.storage.size();
    if descriptor.has(field::MACHINE, machine::REGION | machine::DATA_SPACES) {
        return Err(Invalid::MODE);
    }
    if descriptor.load::<u8>(field::ZONE) != 0 {
        return Err(Invalid::ZONE);
    }
    if descriptor.control_area().is_some_and(|address| address >= size) {
        return Err(Invalid::CONTROL_AREA);
    }
    if descriptor.is_long() {
        /// The facility list is on a doubleword, before this address.
        const ADDRESSES: u32 = 0x7FFF_FFF8;
        let list: u32 = descriptor.load(long::FACILITIES);
        if list & !ADDRESSES != 0 || u64::from(list) + 32 > size {
            return Err(Invalid::FACILITIES);
        }
    } else if !extent.is_preferred && descriptor.load::<u32>(field::SAVED_BITS) == 0 {
        return Err(Invalid::SAVED_BITS);
    }
    Ok(())
}

/// Executes a virtual machine until there is an interception, or until the host CPU has
/// different work. An error in the state description is an [`Invalid`] result.
///
/// - `A`, `G`: the architectures of the host and of the virtual machine.
/// - `cpu`: the host CPU.
/// - `descriptor`: the state description.
fn interpret<A: PageEntry, G: Arch>(
    cpu: &mut Cpu<A>,
    descriptor: &Descriptor,
) -> Result<Result<(), Invalid>, Trap> {
    let extent = match extent_of(descriptor)
        .and_then(|extent| examine(cpu, descriptor, extent).map(|()| extent))
    {
        Ok(extent) => extent,
        Err(invalid) => return Ok(Err(invalid)),
    };
    let prefix =
        u64::from(descriptor.load::<u32>(field::PREFIX)) & 0x7FFF_FFFF & !(G::PREFIX_SIZE - 1);
    if prefix + (G::PREFIX_SIZE - 1) > extent.last {
        return Ok(Err(Invalid::PREFIX));
    }
    let Some(places) = prefix_places(cpu, extent, prefix, G::PREFIX_SIZE) else {
        return Ok(Err(Invalid::PREFIX_FRAME));
    };

    let mut guests = cpu.guests.take().unwrap_or_else(|| Box::new(Guests::new(cpu)));
    let mut guest = guests.take::<G>(cpu);
    guest.load_description(cpu, descriptor, extent, prefix);

    // The host CPU is now in the box, and the stand-in is in its place.
    std::mem::swap(cpu, &mut *guests.stand_in);
    let Guests { stand_in: mut host_cpu, cpus } = *guests;
    // The other CPUs wait for the member that executes instructions.
    std::mem::swap(&mut guest.member, &mut host_cpu.member);
    guest.host = Some(Box::new(Host::new(host_cpu, descriptor.clone(), extent, places)));
    let leave = guest.run_virtual_machine();
    guest.store_description(descriptor, leave);
    let host = guest.host.take().expect("the virtual machine has a host");
    let mut host_cpu =
        host.into_cpu().into_any().downcast::<Cpu<A>>().expect("the type is the same");
    std::mem::swap(&mut guest.member, &mut host_cpu.member);
    std::mem::swap(cpu, &mut *host_cpu);

    cpu.return_registers(&guest);
    let mut guests = Box::new(Guests { stand_in: host_cpu, cpus });
    guests.cpus.push(guest);
    cpu.guests = Some(guests);
    // The host can have work that permits an interruption now.
    cpu.attention = true;
    match leave {
        Leave::HostException(trap) => Err(trap),
        Leave::HostWork => {
            cpu.repeat_instruction();
            Ok(Ok(()))
        }
        _ => Ok(Ok(())),
    }
}

/// Returns the places of the two blocks of the prefix area in main storage, or `None` if the
/// host has no frame for one of them.
///
/// - `cpu`: the host CPU.
/// - `extent`: the places of the main storage of the virtual machine.
/// - `prefix`: the absolute address of the prefix area.
/// - `size`: the size of the prefix area.
fn prefix_places<A: PageEntry>(
    cpu: &mut Cpu<A>,
    extent: Extent,
    prefix: u64,
    size: u64,
) -> Option<[u64; 2]> {
    /// The size of a page.
    const PAGE: u64 = 0x1000;
    // The host can use the data about the last exception of the instruction only.
    let data = (cpu.translation_address, cpu.access_identification);
    let storage = cpu.storage.size();
    let mut place = |address: u64| {
        if extent.is_preferred {
            (address < storage).then_some(address)
        } else {
            HostCpu::locate(cpu, extent.origin + address, Access::Store).ok()
        }
    };
    let first = place(prefix);
    let second = if size > PAGE { place(prefix + PAGE) } else { first };
    (cpu.translation_address, cpu.access_identification) = data;
    Some([first?, second?])
}

impl<A: Arch> Cpu<A> {
    /// Copies the registers that the host and the virtual machine share back to the host. The
    /// state description contains the other registers.
    ///
    /// - `guest`: the CPU of the virtual machine.
    fn return_registers<G: Arch>(&mut self, guest: &Cpu<G>) {
        self.general[..14].copy_from_slice(&guest.general[..14]);
        self.access = guest.access;
        self.vector = guest.vector;
        self.float_control = guest.float_control;
        self.count += guest.count;
    }

    /// Loads the state of a virtual machine.
    ///
    /// - `host`: the host CPU.
    /// - `descriptor`: the state description.
    /// - `extent`: the places of the main storage.
    /// - `prefix`: the prefix register.
    fn load_description<H: Arch>(
        &mut self,
        host: &Cpu<H>,
        descriptor: &Descriptor,
        extent: Extent,
        prefix: u64,
    ) {
        self.general = host.general;
        [self.general[14], self.general[15]] = descriptor.last_registers();
        self.access = host.access;
        self.vector = host.vector;
        self.float_control = host.float_control;
        self.control = descriptor.controls();
        self.programmable_field = descriptor.load(descriptor.programmable_field());
        if descriptor.is_long() {
            self.breaking_event = descriptor.load(long::BREAKING_EVENT);
        }
        self.prefix = prefix;
        self.count = 0;
        self.length = 0;
        self.halt = None;
        self.execute_target = None;
        self.operand_identification = 0;
        self.reset_transaction();
        self.limit = if extent.is_preferred { self.storage.size().min(extent.last + 1) } else { 0 };
        // The registers that the host does not permit cause an interception.
        self.permitted_controls = u64::MAX;
        if !host.has_all_float_registers() {
            self.permitted_controls &= !Cr0::ALL_FLOAT_REGISTERS;
        }
        if host.require_vector().is_err()
            || !descriptor.has(Control::VECTOR.offset, Control::VECTOR.mask)
        {
            self.permitted_controls &= !Cr0::VECTOR;
        }

        self.epoch = descriptor.load(field::EPOCH);
        self.set_cpu_timer(descriptor.load::<u64>(field::CPU_TIMER) as i64);
        self.set_clock_comparator(descriptor.load(field::CLOCK_COMPARATOR));
        // The host program can change all tables while the virtual machine does not execute.
        self.purge_lookaside();
        self.purge_access_list();
    }

    /// Stores the state of the virtual machine and the reason of the interception.
    ///
    /// - `descriptor`: the state description.
    /// - `leave`: the reason.
    fn store_description(&mut self, descriptor: &Descriptor, leave: Leave) {
        self.store_reason(descriptor, leave);
        descriptor.store(field::CPU_TIMER, self.cpu_timer() as u64);
        descriptor.store(field::CLOCK_COMPARATOR, self.clock_comparator());
        descriptor.store(descriptor.programmable_field(), self.programmable_field);
        descriptor.store_last_registers([self.general[14], self.general[15]]);
        descriptor.store_controls(&self.control);
        descriptor.store_psw(&Processor::psw(self));
        if descriptor.is_long() {
            descriptor.store(long::BREAKING_EVENT, self.breaking_event);
        } else {
            let is_pending = self.take_interval_interruption();
            // A different CPU can change the other bits at the same time.
            self.storage
                .update(descriptor.at(field::STATE), |byte| {
                    byte & !state::INTERVAL_TIMER
                        | if is_pending { state::INTERVAL_TIMER } else { 0 }
                })
                .expect("main storage contains the block");
        }
    }

    /// Stores the reason of the interception. If the host program does not see the event, the
    /// old reason does not change.
    ///
    /// - `descriptor`: the state description.
    /// - `leave`: the reason.
    fn store_reason(&mut self, descriptor: &Descriptor, leave: Leave) {
        let reason: u8 = match leave {
            Leave::Instruction { is_completed: false } => 4,
            Leave::Instruction { is_completed: true } => 12,
            Leave::Program { is_operation: false } => 8,
            Leave::Program { is_operation: true } => 44,
            Leave::ExternalRequest => 16,
            Leave::External => 20,
            Leave::InputOutputRequest => 24,
            Leave::Wait => 28,
            Leave::StopRequest => 40,
            Leave::HostWork | Leave::HostException(_) => return,
        };
        descriptor.store(field::REASON, reason);
        let mut flags = 0;
        let mut parameters = [0; 10];
        if matches!(leave, Leave::Instruction { .. } | Leave::Program { is_operation: true })
            && let Some((instruction, is_target)) = self.last_instruction()
        {
            flags |= status::HAS_INSTRUCTION;
            if is_target {
                flags |= status::IS_TARGET;
                if self.length == 6 {
                    // The instruction is `EXRL`, which is longer than `EX`.
                    flags |= status::LONG_EXECUTE;
                }
            }
            parameters[..6].copy_from_slice(&instruction.to_be_bytes()[..6]);
        }
        descriptor.store(field::STATUS, flags);
        descriptor.store_bytes(field::PARAMETERS, &parameters);
    }

    /// Returns the bytes of the instruction before the address in the PSW, and true if an
    /// execute instruction executed it.
    fn last_instruction(&mut self) -> Option<(u64, bool)> {
        let address = self.instruction_address();
        let instruction = self.fetch_instruction(address).ok()?;
        let is_execute = instruction.byte(0) == 0x44
            || instruction.byte(0) == 0xC6 && instruction.byte(1) & 15 == 0;
        Some(if is_execute { (self.executed.0, true) } else { (instruction.0, false) })
    }

    /// Executes the virtual machine until there is a reason to stop.
    fn run_virtual_machine(&mut self) -> Leave {
        let host = self.host.as_deref().expect("the caller connected the host");
        let psw = host.descriptor.psw();
        if self.has_interval_timer() {
            let is_pending = host.descriptor.has(field::STATE, state::INTERVAL_TIMER);
            let idle = host.descriptor.load(field::RESIDUE);
            self.load_interval_timer(is_pending, idle);
        }
        self.psw = Psw::zero();
        if let Err(trap) = self.replace_psw(A::decode_psw(&psw)) {
            self.program_interruption(trap);
        }
        let leave = self.run_until_leave();
        // The state description has no place for the state of a transaction.
        self.abort_between_instructions(Abort::OTHER);
        leave
    }

    /// Runs instructions until there is a reason to stop.
    fn run_until_leave(&mut self) -> Leave {
        let instructions = self.shared_instructions();
        let mut remaining = BUDGET;
        loop {
            if self.member.has_request() {
                // This also gives the reason to stop.
                self.purge_after_request();
            }
            let host = self.host.as_deref().expect("the caller connected the host");
            if let Some(leave) = host.reason() {
                return leave;
            }
            if let Some(leave) = self.requested_leave(host) {
                return leave;
            }
            if remaining == 0 || host.has_work() {
                return Leave::HostWork;
            }
            self.attention = false;
            self.select_events();
            if self.take_external() {
                remaining -= 1;
                continue;
            }
            if self.halt.is_some() {
                if !self.wait_for_timer() {
                    return Leave::Wait;
                }
                remaining -= remaining.min(POLL_INTERVAL);
                continue;
            }
            let interval = remaining.min(POLL_INTERVAL);
            remaining -= if self.needs_checks() {
                self.run_interval(interval, |cpu| cpu.step_with_checks(&instructions))
            } else {
                self.run_interval(interval, |cpu| cpu.step(&instructions))
            };
        }
    }

    /// Returns the reason if the host program requested that the virtual machine stops, and
    /// the PSW permits it.
    ///
    /// - `host`: the host.
    fn requested_leave(&self, host: &Host) -> Option<Leave> {
        /// The bit of the system mask for external interruptions.
        const EXTERNAL_MASK: u8 = 0x01;
        let requests: u8 = host.descriptor.load(field::REQUESTS);
        if requests == 0 {
            return None;
        }
        if requests & request::EXTERNAL != 0 && self.psw.system_mask & EXTERNAL_MASK != 0 {
            Some(Leave::ExternalRequest)
        } else if requests & request::INPUT_OUTPUT != 0 && self.permits_input_output() {
            Some(Leave::InputOutputRequest)
        } else {
            (requests & request::STOP != 0).then_some(Leave::StopRequest)
        }
    }

    /// Waits for a short time if a timer can end the wait state, and the host program permits
    /// that the CPU waits. It returns false if the host program must do the wait.
    fn wait_for_timer(&mut self) -> bool {
        let host = self.host.as_deref().expect("the caller connected the host");
        if !host.has(Control::WAIT_ASSIST) {
            return false;
        }
        let Some(time) = self.time_to_interruption() else { return false };
        // The other CPUs do not wait for a CPU that is not a member.
        self.member.leave();
        std::thread::sleep(time.min(LONGEST_WAIT));
        if self.member.enter() {
            self.purge_after_request();
        }
        true
    }
}
