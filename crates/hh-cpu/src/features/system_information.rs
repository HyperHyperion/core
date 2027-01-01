// SPDX-License-Identifier: QPL-1.0
// CONTROL.C    (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// ESAME.C      (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2021
// LOADPARM.C   (C) Copyright Jan Jaeger, 2004-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2013-2021
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from control.c, esame.c and loadparm.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that describe the machine and the topology of its CPUs.

use std::thread;

use hh_processor::code_page;
use hh_processor::system::{Identity, MAX_CPUS, Partition};

use crate::arch::{Arch, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre, S};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::program::{ProgramCode, Trap};

/// The facility for the topology.
const TOPOLOGY: u16 = 11;
/// The function code that requests the topology.
const CURRENT_CONFIGURATION: u32 = 15;
/// The size of a block of system information, if it contains less data.
const MIN_BLOCK: usize = 256;
/// The maximum number of bytes in one access to storage.
const STORE_LIMIT: usize = 256;
/// A lower number tells that the CPU is faster. This is approximately the number for a CPU
/// with 250 million instructions per second.
const CAPABILITY: u32 = 764_748 / 250;
/// The capacity of one CPU. This is approximately the number for the same CPU.
const CAPACITY: u32 = 250 / 8;
/// The full capability of a machine, in units of 0.001.
const FULL_CAPABILITY: u32 = 1000;
/// Each CPU decreases the capability of all CPUs to this percentage.
const SHARED_PERCENT: u32 = 95;

/// The store-system-information facility.
#[derive(Clone, Copy, Debug)]
pub struct StoreSystemInformation;

impl<A: Arch> Feature<A> for StoreSystemInformation {
    fn name(&self) -> &'static str {
        "store-system-information"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB27D), "STSI", store_system_information);
    }
}

/// The configuration-topology facility.
#[derive(Clone, Copy, Debug)]
pub struct ConfigurationTopology;

impl Feature<ZArch> for ConfigurationTopology {
    fn name(&self) -> &'static str {
        "configuration-topology"
    }

    fn facilities(&self) -> &'static [u16] {
        &[TOPOLOGY]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["store-system-information"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB9A2), "PTF", perform_topology_function);
    }
}

/// A block of system information. The fields that the program does not write contain zeros.
struct Block(Vec<u8>);

impl Block {
    /// Makes a block.
    fn new() -> Self {
        Self(vec![0; MIN_BLOCK])
    }

    /// Writes a field. It makes the block larger if this is necessary.
    ///
    /// - `offset`: the place of the field.
    /// - `bytes`: the contents.
    fn put(&mut self, offset: usize, bytes: impl AsRef<[u8]>) {
        let bytes = bytes.as_ref();
        let end = offset + bytes.len();
        self.0.resize(self.0.len().max(end), 0);
        self.0[offset..end].copy_from_slice(bytes);
    }

    /// Writes a field with characters. Blanks fill the remainder of the field.
    ///
    /// - `offset`: the place of the field.
    /// - `length`: the length of the field.
    /// - `text`: the characters. The function ignores those that do not fit.
    fn put_text(&mut self, offset: usize, length: usize, text: &str) {
        self.put(offset, code_page::to_guest(&format!("{text:<length$.length$}")));
    }

    /// Writes the sequence code and the plant, which are the same for the machine and its
    /// CPUs.
    ///
    /// - `offset`: the place of the two fields.
    /// - `identity`: the data that identifies the machine.
    fn put_sequence(&mut self, offset: usize, identity: &Identity) {
        self.put_text(offset, 16, &format!("{:016X}", identity.serial & 0xFF_FFFF));
        self.put_text(offset + 16, 4, &identity.plant);
    }

    /// Writes the number of CPUs: the sum, and the configured, the standby and the reserved
    /// CPUs.
    ///
    /// - `configured`: the number of CPUs in the machine.
    fn put_cpu_counts(&mut self, configured: u16) {
        const OFFSET: usize = 36;
        let counts = [MAX_CPUS, configured, 0, MAX_CPUS - configured];
        self.put(OFFSET, counts.map(u16::to_be_bytes).as_flattened());
    }

    /// Describes the machine.
    ///
    /// - `identity`: the data that identifies the machine.
    /// - `cpus`: the number of CPUs.
    fn machine(identity: &Identity, cpus: u16) -> Self {
        /// The block contains the percentages for the special types of CPUs.
        const HAS_PERCENTAGES: u8 = 0x80;
        let mut block = Self::new();
        block.put(0, [HAS_PERCENTAGES]);
        block.put_text(32, 16, &identity.manufacturer);
        block.put_text(48, 4, &format!("{:04X}", identity.machine_type));
        block.put_text(64, 16, &identity.model);
        block.put_sequence(80, identity);
        block.put_text(100, 16, &identity.model);
        // The usual, the permanent and the temporary capacity.
        let capacity = (CAPACITY * u32::from(cpus)).to_be_bytes();
        block.put(148, [capacity; 3].as_flattened());
        block.put(160, [100; 5]);
        block
    }

    /// Describes the CPU that executes the instruction.
    ///
    /// - `identity`: the data that identifies the machine.
    /// - `address`: the address of the CPU.
    /// - `is_logical`: true for the CPU of a partition.
    fn cpu(identity: &Identity, address: u16, is_logical: bool) -> Self {
        let mut block = Self::new();
        block.put_sequence(80, identity);
        if is_logical {
            block.put(100, address.to_be_bytes());
        }
        block.put(102, address.to_be_bytes());
        block
    }

    /// Describes all CPUs of the machine.
    ///
    /// - `cpus`: the number of CPUs.
    fn machine_cpus(cpus: u16) -> Self {
        let mut block = Self::new();
        // The nominal, the secondary and the usual capability.
        block.put(24, [CAPABILITY.to_be_bytes(); 3].as_flattened());
        block.put_cpu_counts(cpus);
        // After this number of CPUs, a CPU does not decrease the capability.
        let host_cpus = thread::available_parallelism().map_or(1, usize::from);
        let mut factor = 100 << 8;
        for index in 0..usize::from(MAX_CPUS - 1) {
            if index < host_cpus {
                factor = factor * SHARED_PERCENT / 100;
            }
            let rounded = ((factor + 128) >> 8).max(1) as u16;
            block.put(44 + index * 2, rounded.to_be_bytes());
        }
        block
    }

    /// Describes all CPUs of the partition.
    ///
    /// - `partition`: the partition.
    /// - `cpus`: the number of CPUs.
    fn partition_cpus(partition: &Partition, cpus: u16) -> Self {
        /// The partition shares its CPUs with other partitions.
        const SHARED: u8 = 0x40;
        let mut block = Self::new();
        block.put(32, partition.number.to_be_bytes());
        block.put(35, [SHARED]);
        block.put_cpu_counts(cpus);
        block.put_text(44, 8, &partition.name);
        // The capability, and two fields that have no specified contents.
        block.put(52, [FULL_CAPABILITY.to_be_bytes(); 3].as_flattened());
        block.put(74, cpus.to_be_bytes());
        block
    }

    /// Describes the topology: one container with all CPUs.
    ///
    /// - `addresses`: the addresses of the CPUs.
    /// - `is_vertical`: true for vertical polarization.
    fn topology(addresses: &[u16], is_vertical: bool) -> Self {
        /// The number of CPUs in one entry.
        const GROUP: u16 = 64;
        const MEDIUM_ENTITLEMENT: u8 = 2;
        let mut block = Self(Vec::new());
        // The number of containers, the number of CPUs in each, and the number of levels.
        block.put(8, [1, addresses.len() as u8, 0, 2]);
        block.put(16, [1, 0, 0, 0, 0, 0, 0, 1]);
        for origin in (0..MAX_CPUS).step_by(GROUP.into()) {
            let group = origin..origin + GROUP;
            let members = addresses.iter().filter(|address| group.contains(address));
            let mask = members.fold(0_u64, |mask, address| mask | 1 << 63 >> (address - origin));
            if mask != 0 {
                let entry = block.0.len();
                block.put(entry + 4, [if is_vertical { MEDIUM_ENTITLEMENT } else { 0 }]);
                block.put(entry + 6, origin.to_be_bytes());
                block.put(entry + 8, mask.to_be_bytes());
            }
        }
        let length = block.0.len() as u16;
        block.put(2, length.to_be_bytes());
        block
    }
}

/// `STSI`: stores information about the machine, the partition or the topology.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand, on a page boundary. Register 0 contains the function code and the
///   first selector. Register 1 contains the second selector.
fn store_system_information<A: Arch>(cpu: &mut Cpu<A>, op: S) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    let [first, second] = [0, 1].map(|number| cpu.register::<u32>(Register::new(number)));
    let function = first >> 28;
    let identity = cpu.system().identity();
    let level = if identity.partition.is_some() { 2 } else { 1 };
    let has_topology = cpu.instructions().has_facility(TOPOLOGY);
    if function > level && !(has_topology && function == CURRENT_CONFIGURATION) {
        cpu.psw.condition = 3;
        return Ok(());
    }
    if first & 0x0FFF_FF00 != 0 || second & 0xFFFF_0000 != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if function == 0 {
        cpu.set_register(Register::new(0), first | level << 28);
        cpu.psw.condition = 0;
        return Ok(());
    }
    let at = cpu.operand(op.a2);
    cpu.require_alignment(at.address, 0x1000)?;

    let addresses = cpu.system().signals.addresses();
    let cpus = addresses.len() as u16;
    let address = cpu.cpu_address();
    let block = match (function, first & 0xFF, second, &identity.partition) {
        (1, 1, 1, _) => Block::machine(&identity, cpus),
        (1, 2, 1, _) => Block::cpu(&identity, address, false),
        (1, 2, 2, _) => Block::machine_cpus(cpus),
        (2, 2, 1, _) => Block::cpu(&identity, address, true),
        (2, 2, 2, Some(partition)) => Block::partition_cpus(partition, cpus),
        (CURRENT_CONFIGURATION, 1, 2, _) => {
            Block::topology(&addresses, cpu.system().topology.is_vertical())
        }
        _ => {
            cpu.psw.condition = 3;
            return Ok(());
        }
    };
    // All parts are in one page. Thus only the first part can cause an exception.
    for (offset, part) in (0..).step_by(STORE_LIMIT).zip(block.0.chunks(STORE_LIMIT)) {
        cpu.store_bytes(at.space.at(at.address + offset), part)?;
    }
    if function == CURRENT_CONFIGURATION {
        cpu.system().topology.take_change();
    }
    cpu.psw.condition = 0;
    Ok(())
}

/// `PTF`: changes the polarization, or examines if the topology changed.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the function code. It receives the reason if the
///   machine rejects the request.
fn perform_topology_function(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    /// The polarization is already correct.
    const NO_CHANGE: u64 = 1 << 8;
    cpu.require_supervisor()?;
    let function: u64 = cpu.register(op.r1);
    let topology = &cpu.system().topology;
    cpu.psw.condition = match function {
        0 | 1 if topology.polarize(function == 1) => 0,
        0 | 1 => {
            cpu.set_register(op.r1, function | NO_CHANGE);
            2
        }
        2 => topology.take_change().into(),
        _ => return Err(ProgramCode::SPECIFICATION.into()),
    };
    Ok(())
}
