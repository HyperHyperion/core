// SPDX-License-Identifier: QPL-1.0
// IPL.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// ARCHLVL.C    (C) Copyright Jan Jaeger,   2010-2012
//              (C) Copyright "Fish" (David B. Trout), 2018-2019
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from ipl.c and archlvl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The machine and the functions of the operator.

use std::error::Error;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, mem};

use hh_cpu::{Esa390, FeatureError, FeatureSet, S370, ZArch};
use hh_processor::system::{Identity, MAX_CPUS, System};
use hh_processor::{Clock, Exit, ModeChange, Observer, Processor};
use hh_storage::{ExpandedStorage, MainStorage};

use crate::architecture::Architecture;
use crate::model::Model;
use crate::run::{Halt, Interrupter, Run};

/// The size of main storage in a new machine, in bytes.
const DEFAULT_STORAGE_SIZE: u64 = 2 << 20;

/// The operator requested a configuration that is not possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineError {
    /// The architecture does not permit this size of main storage.
    StorageSize(u64),
    /// Expanded storage cannot have this size.
    ExpandedStorageSize(u64),
    /// The machine cannot have this number of CPUs.
    CpuCount(usize),
    /// The selection of CPU features is not correct.
    Feature(FeatureError),
}

impl fmt::Display for MachineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StorageSize(size) => write!(f, "main storage cannot have {size} bytes"),
            Self::ExpandedStorageSize(size) => {
                write!(f, "expanded storage cannot have {size} bytes")
            }
            Self::CpuCount(count) => write!(f, "the machine cannot have {count} CPUs"),
            Self::Feature(error) => error.fmt(f),
        }
    }
}

impl Error for MachineError {}

impl From<FeatureError> for MachineError {
    fn from(error: FeatureError) -> Self {
        Self::Feature(error)
    }
}

/// One guest machine.
pub struct Machine {
    architecture: Architecture,
    /// The model for each architecture, in the sequence of [`Architecture`].
    models: [Box<dyn Model>; 3],
    storage: Arc<MainStorage>,
    clock: Arc<Clock>,
    /// The CPUs. The number of an element is the address of the CPU. There is always one.
    cpus: Vec<Box<dyn Processor>>,
    /// The data that the CPUs share.
    system: Arc<System>,
    observer: Arc<Mutex<dyn Observer>>,
    /// Ends [`Machine::serve`].
    interrupter: Interrupter,
    /// For each CPU, the last halt that the observer received.
    halts: Vec<Option<Halt>>,
}

impl Machine {
    /// Makes a machine for z/Architecture, with one CPU and 2 MB of main storage.
    ///
    /// - `observer`: receives the events of each CPU that the machine makes.
    pub fn new(observer: Arc<Mutex<dyn Observer>>) -> Result<Self, MachineError> {
        let architecture = Architecture::default();
        let models: [Box<dyn Model>; 3] = [
            Box::new(FeatureSet::<S370>::default()),
            Box::new(FeatureSet::<Esa390>::default()),
            Box::new(FeatureSet::<ZArch>::default()),
        ];
        let storage = new_storage(DEFAULT_STORAGE_SIZE)?;
        let clock = Arc::new(Clock::default());
        let system = Arc::new(System::new(Arc::clone(&storage), architecture.channel_mode()));
        let interrupter = Interrupter::new(Arc::clone(&system.signals));
        let mut machine = Self {
            architecture,
            models,
            storage,
            clock,
            cpus: Vec::new(),
            system,
            observer,
            interrupter,
            halts: Vec::new(),
        };
        machine.set_cpu_count(1)?;
        Ok(machine)
    }

    /// Returns the architecture.
    pub fn architecture(&self) -> Architecture {
        self.architecture
    }

    /// Returns main storage.
    pub fn storage(&self) -> &Arc<MainStorage> {
        &self.storage
    }

    /// Returns the CPU with the address zero, to read its state.
    pub fn cpu(&self) -> &dyn Processor {
        &*self.cpus[0]
    }

    /// Returns the CPU with the address zero, to operate it.
    pub fn cpu_mut(&mut self) -> &mut dyn Processor {
        &mut *self.cpus[0]
    }

    /// Returns all CPUs, in the sequence of their addresses.
    pub fn cpus(&self) -> &[Box<dyn Processor>] {
        &self.cpus
    }

    /// Returns all CPUs, to operate them.
    pub fn cpus_mut(&mut self) -> &mut [Box<dyn Processor>] {
        &mut self.cpus
    }

    /// Returns the clock that all CPUs use.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Returns the object that ends [`Machine::serve`] from a different host thread.
    pub fn interrupter(&self) -> Interrupter {
        self.interrupter.clone()
    }

    /// Lets the CPUs execute instructions, each in its own host thread. It returns when no
    /// CPU can continue and no channel program runs, or after the time limit. The result tells
    /// for each CPU why it ended. [`Exit::Budget`] means that the CPU can continue.
    ///
    /// - `limit`: the time limit.
    pub fn run(&mut self, limit: Duration) -> Vec<Exit> {
        self.execute(Some(limit))
    }

    /// Lets the CPUs execute instructions until a call of [`Interrupter::interrupt`]. The
    /// function does not return when no CPU can continue, because the operator, a terminal or
    /// a timer can start a CPU again. An interrupt from before the call also ends the
    /// function. See [`Machine::run`] about the result.
    pub fn serve(&mut self) -> Vec<Exit> {
        let exits = self.execute(None);
        self.interrupter.accept();
        exits
    }

    /// Runs the CPUs. It changes the architecture or resets the machine when a program requests
    /// it.
    ///
    /// - `limit`: the time limit, or `None` to continue until an interrupt.
    fn execute(&mut self, limit: Option<Duration>) -> Vec<Exit> {
        let begin = Instant::now();
        loop {
            let run = Run::new(&self.system, &self.observer, &self.interrupter, begin, limit);
            let mut exits = run.drive_all(&mut self.cpus, &mut self.halts);
            let request = exits
                .iter()
                .position(|exit| matches!(exit, Exit::ChangeMode(_) | Exit::Restart(_)));
            let Some(sender) = request else { return exits };
            match exits[sender] {
                Exit::ChangeMode(change) if self.change_mode(change, sender).is_err() => {
                    exits[sender] = Exit::Unsupported("the CPU features of the new architecture");
                    return exits;
                }
                // The addresses agree with `MAX_CPUS`.
                Exit::Restart(restart) => self.restart(restart, sender as u16),
                _ => {}
            }
            if limit.is_some_and(|limit| begin.elapsed() >= limit) {
                exits[sender] = Exit::Budget;
                return exits;
            }
        }
    }

    /// Changes the architecture while a program runs. Main storage does not change, and the
    /// CPUs keep their state.
    ///
    /// - `change`: the change that the program requested.
    /// - `sender`: the address of the CPU that requested it.
    fn change_mode(&mut self, change: ModeChange, sender: usize) -> Result<(), MachineError> {
        let architecture = match change {
            ModeChange::ToEsa390 => Architecture::Esa390,
            _ => Architecture::ZArch,
        };
        let new = self.build_cpus(self.cpus.len(), architecture, &self.storage)?;
        let old = mem::replace(&mut self.cpus, new);
        for (address, (new, old)) in self.cpus.iter_mut().zip(old).enumerate() {
            let mut state = old.into_state();
            state.change_mode(change, address == sender);
            new.set_state(state);
        }
        self.architecture = architecture;
        self.system.channels.set_mode(architecture.channel_mode());
        Ok(())
    }

    /// Makes CPUs that give their events to the observer.
    ///
    /// - `count`: the number of CPUs.
    /// - `architecture`: the architecture.
    /// - `storage`: the main storage.
    fn build_cpus(
        &self,
        count: usize,
        architecture: Architecture,
        storage: &Arc<MainStorage>,
    ) -> Result<Vec<Box<dyn Processor>>, MachineError> {
        let mut cpus = self.models[architecture as usize].build(count, storage, &self.clock)?;
        for cpu in &mut cpus {
            cpu.observe(Box::new(Arc::clone(&self.observer)));
        }
        Ok(cpus)
    }

    /// Gives a message to the operator.
    ///
    /// - `text`: the message.
    pub(crate) fn tell(&self, text: &str) {
        self.observer.lock().unwrap_or_else(PoisonError::into_inner).message(text);
    }

    /// Returns the data that all CPUs share.
    pub fn system(&self) -> &System {
        &self.system
    }

    /// Returns the same data as [`Machine::system`], for a host thread that uses it while the
    /// machine runs. The object does not change during the life of the machine.
    pub fn shared_system(&self) -> &Arc<System> {
        &self.system
    }

    /// Returns the data that identifies the machine to the guest.
    pub fn identity(&self) -> Arc<Identity> {
        self.system.identity()
    }

    /// Changes the data that identifies the machine to the guest.
    ///
    /// - `identity`: the new data.
    pub fn set_identity(&mut self, identity: Identity) {
        self.system.set_identity(identity);
    }

    /// Changes the number of CPUs. This does an initial CPU reset of each CPU. The general
    /// registers of the CPUs that stay do not change.
    ///
    /// - `count`: the number of CPUs.
    pub fn set_cpu_count(&mut self, count: usize) -> Result<(), MachineError> {
        if !(1..=MAX_CPUS.into()).contains(&count) {
            return Err(MachineError::CpuCount(count));
        }
        self.replace_cpus(count, self.architecture, Arc::clone(&self.storage))
    }

    /// Changes the architecture and does an initial CPU reset. Main storage and
    /// the general registers do not change. If main storage is too small or too
    /// large for the architecture, the machine replaces it.
    ///
    /// - `architecture`: the new architecture.
    pub fn set_architecture(&mut self, architecture: Architecture) -> Result<(), MachineError> {
        let sizes = architecture.storage_sizes();
        let size = self.storage.size().clamp(*sizes.start(), *sizes.end());
        let storage =
            if size == self.storage.size() { self.storage.clone() } else { new_storage(size)? };
        self.replace_cpus(self.cpus.len(), architecture, storage)
    }

    /// Replaces main storage. The new storage contains zeros.
    ///
    /// - `size`: the number of bytes, a multiple of 4096.
    pub fn set_storage_size(&mut self, size: u64) -> Result<(), MachineError> {
        if !self.architecture.storage_sizes().contains(&size) {
            return Err(MachineError::StorageSize(size));
        }
        self.replace_cpus(self.cpus.len(), self.architecture, new_storage(size)?)
    }

    /// Replaces expanded storage. The new storage contains zeros.
    ///
    /// - `size`: the number of bytes, a multiple of 4096. Zero removes expanded storage.
    pub fn set_expanded_storage_size(&mut self, size: u64) -> Result<(), MachineError> {
        // A block number has 32 bits.
        const LIMIT: u64 = 1 << 44;
        let error = MachineError::ExpandedStorageSize(size);
        let storage = match size {
            0 => None,
            1..=LIMIT => Some(Arc::new(ExpandedStorage::new(size).map_err(|_| error)?)),
            _ => return Err(error),
        };
        self.system.set_expanded_storage(storage);
        Ok(())
    }

    /// Turns a CPU feature on or off, in the current architecture. This does an
    /// initial CPU reset.
    ///
    /// - `name`: the name of the feature.
    /// - `on`: the new state.
    pub fn set_feature(&mut self, name: &str, on: bool) -> Result<(), MachineError> {
        self.models[self.architecture as usize].set_feature(name, on)?;
        self.replace_cpus(self.cpus.len(), self.architecture, Arc::clone(&self.storage))
    }

    /// Does a system reset. It stops and resets all CPUs. A z/Architecture machine changes to
    /// ESA/390.
    pub fn reset(&mut self) -> Result<(), MachineError> {
        self.system.topology.polarize(false);
        self.system.topology.take_change();
        self.system.take_interrupt_key();
        self.system.service.reset();
        if self.architecture == Architecture::ZArch {
            return self.set_architecture(Architecture::Esa390);
        }
        self.cpus.iter_mut().for_each(|cpu| cpu.reset());
        self.system.channels.reset();
        Ok(())
    }

    /// Does a system reset, and clears main storage, the storage keys and all registers.
    pub fn reset_clear(&mut self) -> Result<(), MachineError> {
        self.reset()?;
        for cpu in &mut self.cpus {
            cpu.initial_reset();
            for register in 0..16 {
                cpu.set_general_register(register, 0);
            }
        }
        self.storage.clear();
        if let Some(storage) = self.system.expanded_storage() {
            storage.clear();
        }
        self.system.renew_wrapping_keys();
        Ok(())
    }

    /// Replaces the CPUs, and resets the channel subsystem. The general registers do not
    /// change. If the function returns an error, the machine does not change.
    ///
    /// - `count`: the number of new CPUs.
    /// - `architecture`: the architecture of the new CPUs.
    /// - `storage`: the main storage of the new CPUs.
    fn replace_cpus(
        &mut self,
        count: usize,
        architecture: Architecture,
        storage: Arc<MainStorage>,
    ) -> Result<(), MachineError> {
        let mut cpus = self.build_cpus(count, architecture, &storage)?;
        self.system.channels.reset();
        self.system.channels.set_mode(architecture.channel_mode());
        self.system.channels.set_storage(Arc::clone(&storage));
        // The addresses agree with `MAX_CPUS`.
        for (address, cpu) in (0..).zip(&mut cpus) {
            cpu.connect(&self.system, address);
        }
        for (new, old) in cpus.iter_mut().zip(&self.cpus) {
            for register in 0..16 {
                new.set_general_register(register, old.general_register(register));
            }
        }
        (self.architecture, self.storage, self.cpus) = (architecture, storage, cpus);
        Ok(())
    }
}

/// Makes main storage.
///
/// - `size`: the number of bytes.
fn new_storage(size: u64) -> Result<Arc<MainStorage>, MachineError> {
    MainStorage::new(size).map(Arc::new).map_err(|_| MachineError::StorageSize(size))
}
