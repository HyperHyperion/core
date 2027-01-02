// SPDX-License-Identifier: QPL-1.0

//! The instruction interpreter.
//!
//! [`Cpu`] executes the instructions of one guest CPU. The type parameter, an
//! [`Arch`], selects S/370, ESA/390 or z/Architecture. The compiler makes a
//! separate interpreter for each one. Thus the interpreter does not test the
//! architecture while it runs.
//!
//! # CPU features
//!
//! The interpreter core contains no instructions. Each CPU function is a
//! [`Feature`]: a module that contains its instructions, the facility bits that
//! it reports to the guest, and the names of the features that it needs.
//!
//! A [`FeatureSet`] selects features and builds an [`InstructionSet`] from them.
//! The CPU then calls each instruction through one table. Thus the number of
//! features does not change the speed of an instruction. If a feature is off,
//! its instructions cause an operation exception.
//!
//! See `docs/CPU.md` for the procedure to add a feature.

mod access;
mod arch;
mod cpu;
mod feature;
pub mod features;
pub mod float;
pub mod format;
mod input_output;
mod instruction_set;
mod interpretive;
mod interruption;
pub mod linkage_stack;
pub mod long_operand;
mod machine_check;
pub mod operand;
pub mod operation;
pub mod packed;
mod program;
mod program_event;
mod psw;
pub mod search;
mod signals;
mod space;
mod state;
mod timer;
mod tracing;
mod transaction;
pub mod translation;
pub mod unicode;
pub mod vector;

pub use arch::{Arch, Cr0, Esa390, PswSlots, S370, ZArch};
pub use cpu::Cpu;
pub use feature::{Feature, FeatureError, FeatureSet};
pub use instruction_set::{Execute, Handler, Installer, InstructionSet, Opcode};
pub use program::{ProgramCode, Trap};
pub use psw::{AddressMode, Psw};
pub use space::{Location, Space};
pub use tracing::{TraceControls, TraceEntry};
