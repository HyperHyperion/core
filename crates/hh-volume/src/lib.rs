// SPDX-License-Identifier: QPL-1.0

//! The data sets on a disk of MVS and its successors. A program can read them without a machine.
//!
//! The table of contents of a volume (VTOC) has one or more labels for each data set. A label
//! gives the format of the data set, and its extents, which are its parts on the disk.
//!
//! - [`Volume`] opens a disk, and reads the labels and the blocks.
//! - [`Dataset`] contains the data of the labels.
//! - [`Member`] is an entry in the directory of a partitioned data set.
//! - [`RecordReader`] finds the records in the blocks.

mod dataset;
mod directory;
mod record;
mod volume;

use std::io;

pub use dataset::{Dataset, Date, Extent, Organization, RecordFormat, RecordKind};
pub use directory::Member;
pub use record::RecordReader;
pub use volume::{Position, Volume};

/// Makes the error for data that are not correct.
///
/// - `reason`: the reason.
fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// Reads two bytes as a number. The highest byte is the first one.
///
/// - `bytes`: the bytes.
/// - `start`: the position of the first byte.
fn half(bytes: &[u8], start: usize) -> u16 {
    u16::from_be_bytes([bytes[start], bytes[start + 1]])
}
