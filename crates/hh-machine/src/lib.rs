// SPDX-License-Identifier: QPL-1.0

//! The guest machine.
//!
//! A [`Machine`] holds the parts of one guest system: main storage, the
//! architecture, the CPU features and the CPUs. It has the functions that an
//! operator uses, such as reset, restart and a change of the architecture.
//!
//! The machine selects an architecture while it runs, but the interpreter
//! selects it when the compiler makes the program. A [`Model`] connects the two:
//! it makes a CPU for one architecture, and hides the type of that CPU.

mod architecture;
mod load;
mod machine;
mod model;
mod run;

pub use architecture::{Architecture, UnknownArchitecture};
pub use load::{Image, LoadError, LoadOptions};
pub use machine::{Machine, MachineError};
pub use model::Model;
pub use run::Interrupter;
