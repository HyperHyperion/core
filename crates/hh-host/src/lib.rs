// SPDX-License-Identifier: QPL-1.0

//! Access to the host operating system.
//!
//! Only this crate calls the host. Thus the other crates are the same on all
//! hosts.

pub mod acceptor;
pub mod file;
pub mod link;
pub mod network;
pub mod pair;
pub mod program;
pub mod socket;
pub mod standard;

/// Returns the name of the host computer.
pub fn name() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}
