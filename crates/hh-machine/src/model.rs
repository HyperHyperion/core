// SPDX-License-Identifier: QPL-1.0

//! The connection between the machine and the interpreters.

use std::sync::Arc;

use hh_cpu::{Arch, Cpu, FeatureError, FeatureSet};
use hh_processor::{Clock, Processor};
use hh_storage::MainStorage;

/// Makes CPUs of one architecture.
///
/// The machine has one model for each architecture. A different execution engine
/// can add its own models.
pub trait Model: Send {
    /// Turns a CPU feature on or off. The change applies to CPUs that the model
    /// makes after this call.
    ///
    /// - `name`: the name of the feature.
    /// - `on`: the new state.
    fn set_feature(&mut self, name: &str, on: bool) -> Result<(), FeatureError>;

    /// Makes a CPU. The CPU is in the state after an initial reset.
    ///
    /// - `storage`: the main storage that the CPU uses.
    /// - `clock`: the time-of-day clock that the CPU uses.
    fn build(
        &self,
        storage: Arc<MainStorage>,
        clock: Arc<Clock>,
    ) -> Result<Box<dyn Processor>, FeatureError>;
}

impl<A: Arch> Model for FeatureSet<A> {
    fn set_feature(&mut self, name: &str, on: bool) -> Result<(), FeatureError> {
        self.set(name, on)
    }

    fn build(
        &self,
        storage: Arc<MainStorage>,
        clock: Arc<Clock>,
    ) -> Result<Box<dyn Processor>, FeatureError> {
        Ok(Box::new(Cpu::<A>::new(storage, clock, Arc::new(FeatureSet::build(self)?))))
    }
}
