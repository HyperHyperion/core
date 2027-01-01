// SPDX-License-Identifier: QPL-1.0
// IPL.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// ARCHLVL.C    (C) Copyright Jan Jaeger,   2010-2012
//              (C) Copyright "Fish" (David B. Trout), 2018-2019
// Translated to Rust from ipl.c and archlvl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The machine and the functions of the operator.

use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex};

use hh_cpu::{Esa390, FeatureError, FeatureSet, S370, ZArch};
use hh_processor::{Clock, Observer, Processor};
use hh_storage::MainStorage;

use crate::architecture::Architecture;
use crate::model::Model;

/// The size of main storage in a new machine, in bytes.
const DEFAULT_STORAGE_SIZE: u64 = 2 << 20;

/// The operator requested a configuration that is not possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineError {
    /// The architecture does not permit this size of main storage.
    StorageSize(u64),
    /// The selection of CPU features is not correct.
    Feature(FeatureError),
}

impl fmt::Display for MachineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StorageSize(size) => write!(f, "main storage cannot have {size} bytes"),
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

/// One guest machine. At this time, it has one CPU.
pub struct Machine {
    architecture: Architecture,
    /// The model for each architecture, in the sequence of [`Architecture`].
    models: [Box<dyn Model>; 3],
    storage: Arc<MainStorage>,
    clock: Arc<Clock>,
    cpu: Box<dyn Processor>,
    observer: Arc<Mutex<dyn Observer>>,
}

impl Machine {
    /// Makes a machine for z/Architecture, with 2 MB of main storage.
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
        let model = &models[architecture as usize];
        let mut cpu = model.build(Arc::clone(&storage), Arc::clone(&clock))?;
        cpu.observe(Box::new(Arc::clone(&observer)));
        Ok(Self { architecture, models, storage, clock, cpu, observer })
    }

    /// Returns the architecture.
    pub fn architecture(&self) -> Architecture {
        self.architecture
    }

    /// Returns main storage.
    pub fn storage(&self) -> &MainStorage {
        &self.storage
    }

    /// Returns the CPU, to read its state.
    pub fn cpu(&self) -> &dyn Processor {
        &*self.cpu
    }

    /// Returns the CPU, to operate it.
    pub fn cpu_mut(&mut self) -> &mut dyn Processor {
        &mut *self.cpu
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
        self.replace_cpu(architecture, storage)
    }

    /// Replaces main storage. The new storage contains zeros.
    ///
    /// - `size`: the number of bytes, a multiple of 4096.
    pub fn set_storage_size(&mut self, size: u64) -> Result<(), MachineError> {
        if !self.architecture.storage_sizes().contains(&size) {
            return Err(MachineError::StorageSize(size));
        }
        self.replace_cpu(self.architecture, new_storage(size)?)
    }

    /// Turns a CPU feature on or off, in the current architecture. This does an
    /// initial CPU reset.
    ///
    /// - `name`: the name of the feature.
    /// - `on`: the new state.
    pub fn set_feature(&mut self, name: &str, on: bool) -> Result<(), MachineError> {
        self.models[self.architecture as usize].set_feature(name, on)?;
        self.replace_cpu(self.architecture, Arc::clone(&self.storage))
    }

    /// Does a system reset clear. It clears main storage, the storage keys and
    /// all registers. A z/Architecture machine changes to ESA/390.
    pub fn reset_clear(&mut self) -> Result<(), MachineError> {
        if self.architecture == Architecture::ZArch {
            self.set_architecture(Architecture::Esa390)?;
        }
        self.cpu.initial_reset();
        for register in 0..16 {
            self.cpu.set_general_register(register, 0);
        }
        self.storage.clear();
        Ok(())
    }

    /// Replaces the CPU. The general registers do not change. If the function
    /// returns an error, the machine does not change.
    ///
    /// - `architecture`: the architecture of the new CPU.
    /// - `storage`: the main storage of the new CPU.
    fn replace_cpu(
        &mut self,
        architecture: Architecture,
        storage: Arc<MainStorage>,
    ) -> Result<(), MachineError> {
        let model = &self.models[architecture as usize];
        let mut cpu = model.build(Arc::clone(&storage), Arc::clone(&self.clock))?;
        cpu.observe(Box::new(Arc::clone(&self.observer)));
        for register in 0..16 {
            cpu.set_general_register(register, self.cpu.general_register(register));
        }
        (self.architecture, self.storage, self.cpu) = (architecture, storage, cpu);
        Ok(())
    }
}

/// Makes main storage.
///
/// - `size`: the number of bytes.
fn new_storage(size: u64) -> Result<Arc<MainStorage>, MachineError> {
    MainStorage::new(size).map(Arc::new).map_err(|_| MachineError::StorageSize(size))
}
