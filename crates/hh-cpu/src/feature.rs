// SPDX-License-Identifier: QPL-1.0

//! CPU features, and the selection of them.

use std::error::Error;
use std::fmt;

use crate::arch::Arch;
use crate::instruction_set::{Installer, InstructionSet, Opcode};

/// A CPU function that the operator can turn on and off.
///
/// A feature is a self-contained module. To add one, implement this trait and
/// add the value to a [`FeatureSet`]. No other part of the CPU changes.
///
/// A feature for all architectures implements `Feature<A>` for each `A: Arch`.
/// A feature for one architecture implements, for example, `Feature<ZArch>`.
/// Thus the compiler rejects a feature in the incorrect architecture.
pub trait Feature<A: Arch>: Sync {
    /// Returns the name that the operator and the configuration file use.
    fn name(&self) -> &'static str;

    /// Returns the facility bits that the guest sees while the feature is on.
    ///
    /// Report a bit only if the feature contains all functions of the facility.
    /// A guest does not test for each function.
    fn facilities(&self) -> &'static [u16] {
        &[]
    }

    /// Returns the names of the features that this feature needs.
    fn requires(&self) -> &'static [&'static str] {
        &[]
    }

    /// Adds the instructions of the feature.
    ///
    /// - `installer`: receives each instruction.
    fn install(&self, installer: &mut Installer<A>);
}

/// The selection of features is not correct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureError {
    /// No feature has this name.
    Unknown(String),
    /// Two features in the set have this name.
    Duplicate(&'static str),
    /// A feature that is on needs a feature that is off or not in the set.
    Missing {
        /// The feature that is on.
        feature: &'static str,
        /// The feature that it needs.
        requires: &'static str,
    },
    /// Two features contain the same instruction.
    Conflict {
        /// The operation code of the instruction.
        opcode: Opcode,
        /// The names of the two features.
        features: [&'static str; 2],
    },
}

impl fmt::Display for FeatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "there is no CPU feature with the name {name}"),
            Self::Duplicate(name) => write!(f, "two CPU features have the name {name}"),
            Self::Missing { feature, requires } => {
                write!(f, "the CPU feature {feature} needs the feature {requires}")
            }
            Self::Conflict { opcode, features: [first, second] } => {
                write!(f, "the CPU features {first} and {second} both contain instruction {opcode}")
            }
        }
    }
}

impl Error for FeatureError {}

/// A list of features, each of which is on or off.
pub struct FeatureSet<A: Arch> {
    features: Vec<(&'static dyn Feature<A>, bool)>,
}

impl<A: Arch> Default for FeatureSet<A> {
    /// Makes a set with the features of the architecture, in their usual state.
    fn default() -> Self {
        Self { features: A::features() }
    }
}

impl<A: Arch> FeatureSet<A> {
    /// Makes a set that contains no features.
    pub fn empty() -> Self {
        Self { features: Vec::new() }
    }

    /// Adds a feature and turns it on.
    ///
    /// - `feature`: the feature.
    pub fn add(&mut self, feature: &'static dyn Feature<A>) -> Result<(), FeatureError> {
        if self.iter().any(|(name, _)| name == feature.name()) {
            return Err(FeatureError::Duplicate(feature.name()));
        }
        self.features.push((feature, true));
        Ok(())
    }

    /// Turns a feature on or off.
    ///
    /// - `name`: the name of the feature.
    /// - `on`: true to turn it on.
    pub fn set(&mut self, name: &str, on: bool) -> Result<(), FeatureError> {
        let entry = self.features.iter_mut().find(|(feature, _)| feature.name() == name);
        let (_, state) = entry.ok_or_else(|| FeatureError::Unknown(name.to_owned()))?;
        *state = on;
        Ok(())
    }

    /// Returns the name of each feature, and true if the feature is on.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, bool)> {
        self.features.iter().map(|(feature, on)| (feature.name(), *on))
    }

    /// Builds the instruction set of the features that are on.
    pub fn build(&self) -> Result<InstructionSet<A>, FeatureError> {
        let mut installer = Installer::new();
        for (feature, _) in self.features.iter().filter(|(_, on)| *on) {
            for &requires in feature.requires() {
                if !self.iter().any(|(name, on)| on && name == requires) {
                    return Err(FeatureError::Missing { feature: feature.name(), requires });
                }
            }
            installer.begin(feature.name(), feature.facilities());
            feature.install(&mut installer);
        }
        installer.finish()
    }
}

impl<A: Arch> fmt::Debug for FeatureSet<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}
