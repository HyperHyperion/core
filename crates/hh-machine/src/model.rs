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

    /// Makes CPUs. They are in the state after an initial reset.
    ///
    /// - `count`: the number of CPUs.
    /// - `storage`: the main storage that the CPU uses.
    /// - `clock`: the time-of-day clock that the CPU uses.
    fn build(
        &self,
        count: usize,
        storage: &Arc<MainStorage>,
        clock: &Arc<Clock>,
    ) -> Result<Vec<Box<dyn Processor>>, FeatureError>;
}

impl<A: Arch> Model for FeatureSet<A> {
    fn set_feature(&mut self, name: &str, on: bool) -> Result<(), FeatureError> {
        self.set(name, on)
    }

    fn build(
        &self,
        count: usize,
        storage: &Arc<MainStorage>,
        clock: &Arc<Clock>,
    ) -> Result<Vec<Box<dyn Processor>>, FeatureError> {
        let instructions = Arc::new(FeatureSet::build(self)?);
        let cpu = || Cpu::<A>::new(storage.clone(), clock.clone(), instructions.clone());
        Ok((0..count).map(|_| Box::new(cpu()) as _).collect())
    }
}
