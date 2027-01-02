// SPDX-License-Identifier: QPL-1.0

//! Main storage and storage keys.
//!
//! All guest CPUs and all channels share one [`MainStorage`]. Thus each method
//! uses a shared reference, and each access to storage is atomic.
//!
//! - [`MainStorage`] holds the bytes of guest storage at absolute addresses.
//! - [`ExpandedStorage`] holds the blocks of expanded storage.
//! - [`StorageKeys`] holds the access-control, reference and change bits.
//! - [`CpuGroup`] sends requests to all CPUs.
//! - [`PrivateArea`] holds the changes that other CPUs must not see before their time.
//! - [`ProgramLocks`] holds the locks of `PERFORM LOCKED OPERATION`.
//!
//! This crate does not know about prefixing, address translation or protection.
//! The CPU and the channels apply those rules before they use this crate.

mod block;
mod cpu_group;
mod expanded_storage;
mod keys;
mod main_storage;
mod private;
mod program_locks;

pub use block::Difference;
pub use cpu_group::{CpuGroup, Member};
pub use expanded_storage::{ExpandedBlock, ExpandedStorage};
pub use keys::{KeyBlock, StorageKey, StorageKeys};
pub use main_storage::{Addressing, InvalidSize, MainStorage, PAGE_SIZE, StorageInt};
pub use private::PrivateArea;
pub use program_locks::ProgramLocks;
