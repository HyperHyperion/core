// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands that announce the tracks and the operations of the commands after them.

use hh_channel::{Transfer, UnitStatus};
use hh_devices::disk::Access;
use hh_devices::disk::track::home_address;

use super::chain::{Domain, Extent, FileMask, Start, TrackAddress, operation, track_address};
use super::operation::{Done, Operation};
use super::parameters::Parameters;
use super::position::Orientation;
use super::sense::Fault;

/// The bit of the auxiliary byte that tells that the command contains the length of a record.
const HAS_LENGTH: u8 = 0x80;
/// The bit of the auxiliary byte that permits a read of a count field after the last record.
const READS_COUNT: u8 = 0x01;
/// The attributes that all extents must have.
const EXTENDED_MODE: u8 = 0xC0;
/// The number of bytes in the command `PREFIX`, without the additional bytes of its parts.
const PREFIX_LENGTH: usize = 64;

/// The formats of the command `PREFIX`.
mod prefix {
    /// The command defines an extent.
    pub(super) const EXTENT: u8 = 0;
    /// The command also locates a record.
    pub(super) const LOCATE: u8 = 1;
    /// The command also does a function of the subsystem.
    pub(super) const SUBSYSTEM: u8 = 2;
    /// The bit which tells that the command contains an extent.
    pub(super) const HAS_EXTENT: u8 = 0x80;
    /// The bit which tells that the program already examined the parameters.
    pub(super) const IS_EXAMINED: u8 = 0x08;
}

/// Returns an error if a parameter is not correct.
///
/// - `is_correct`: the parameter is correct.
fn require(is_correct: bool) -> Done<()> {
    if is_correct { Ok(()) } else { Err(Fault::PARAMETER) }
}

/// Returns the part of the track that an operation byte contains.
///
/// - `byte`: the operation byte.
fn start_of(byte: u8) -> Start {
    match byte >> 6 {
        0 => Start::Count,
        1 => Start::Home,
        2 => Start::Data,
        _ => Start::Index,
    }
}

/// The parameters that the two locate commands have in the same format.
struct Target {
    domain: Domain,
    track: TrackAddress,
    /// The identification of the record, or the home address of the track.
    search: [u8; 5],
}

/// How the control unit examines the parameters of an extent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// It examines all parameters.
    Full,
    /// It examines all parameters other than the end. The operation after the command does not
    /// use the end.
    WithoutEnd,
    /// The program already examined the parameters.
    Skip,
}

impl Operation<'_> {
    /// Defines the tracks that the channel program can use.
    ///
    /// - `data`: the data of the command.
    pub(super) fn define_extent(&mut self, data: &mut Transfer<'_>) -> Done {
        let parameters = Parameters::new(data).read()?;
        self.set_extent(parameters, Check::Full)
    }

    /// Defines the tracks that the channel program can use. If the program defines an extent more
    /// than one time, the new extent must be in the old one.
    ///
    /// - `parameters`: the parameters.
    /// - `check`: how to examine them.
    fn set_extent(&mut self, parameters: [u8; 16], check: Check) -> Done {
        self.outside_domain()?;
        let is_storage_server = self.properties.control_unit.is_storage_server();
        let longest = self.properties.disk_type.family.longest_record_zero + 8;
        let chain = &mut self.state.chain;
        if chain.has_mask {
            return Err(Fault::SEQUENCE);
        }
        let [mask, attributes, b0, b1, z0, z1, z2, _, f0, f1, f2, f3, l0, l1, l2, l3] = parameters;
        let block_size = match u16::from_be_bytes([b0, b1]) {
            0 => longest,
            size => size,
        };
        let extent = Extent {
            first: track_address([f0, f1, f2, f3]),
            last: track_address([l0, l1, l2, l3]),
        };
        let new_mask = FileMask::new(mask, is_storage_server);
        if check != Check::Skip {
            let is_same = new_mask == Some(chain.mask)
                && attributes == chain.attributes
                && block_size == chain.block_size;
            if chain.has_extent && !is_same {
                return Err(Fault::SEQUENCE);
            }
            require(attributes & EXTENDED_MODE == EXTENDED_MODE)?;
            require(block_size <= longest && [z0, z1, z2] == [0; 3])?;
            let is_inside = match check {
                Check::WithoutEnd => extent.first >= chain.extent.first,
                _ => {
                    extent.first <= extent.last
                        && chain.extent.contains(extent.first)
                        && chain.extent.contains(extent.last)
                }
            };
            if !is_inside {
                return Err(if chain.has_extent { Fault::SEQUENCE } else { Fault::PARAMETER });
            }
        }
        chain.mask = new_mask.ok_or(Fault::PARAMETER)?;
        chain.attributes = attributes;
        chain.block_size = block_size;
        chain.extent = extent;
        chain.has_extent = true;
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the program cannot start a locate record domain now.
    fn permits_locate(&self) -> Done<()> {
        self.outside_domain()?;
        let chain = &self.state.chain;
        if chain.has_extent || chain.has_initial_program { Ok(()) } else { Err(Fault::SEQUENCE) }
    }

    /// Returns an error if the operation writes, but the disk is read-only.
    ///
    /// - `operation`: the code of the operation.
    fn permits_operation(&self, operation: u8) -> Done<()> {
        let is_write = matches!(
            operation,
            operation::WRITE | operation::WRITE_ANY | operation::FORMAT | operation::WRITE_TRACK
        );
        if is_write && self.disk.access() == Access::ReadOnly {
            return Err(Fault::READ_ONLY_DOMAIN);
        }
        Ok(())
    }

    /// Reads the parameters that the two locate commands have in the same format.
    ///
    /// - `parameters`: the first 16 parameter bytes.
    /// - `operation`: the code of the operation.
    /// - `counts_last`: the operations that permit a read of a count field after the last record.
    /// - `is_examined`: the program already examined the parameters.
    fn read_target(
        &self,
        parameters: &[u8; 16],
        operation: u8,
        counts_last: &[u8],
        is_examined: bool,
    ) -> Done<Target> {
        let [first, auxiliary, zero, remaining, c0, c1, h0, h1, search @ .., sector, l0, l1] =
            *parameters;
        let track = track_address([c0, c1, h0, h1]);
        let given_length = u16::from_be_bytes([l0, l1]);
        let has_length = auxiliary & HAS_LENGTH != 0;
        let reads_count_last = auxiliary & READS_COUNT != 0;
        let chain = &self.state.chain;
        if !is_examined {
            let geometry = self.disk.geometry();
            let sectors = self.properties.disk_type.family.sectors;
            require(auxiliary & !(HAS_LENGTH | READS_COUNT) == 0 && zero == 0)?;
            require(!reads_count_last || (counts_last.contains(&operation) && remaining >= 2))?;
            // Only the operation that does nothing has no domain.
            require((operation == operation::ORIENT) == (remaining == 0))?;
            require(track.0 < geometry.cylinders && track.1 < geometry.heads)?;
            let uses_end = !matches!(operation, operation::READ_ANY | operation::WRITE_ANY);
            if track < chain.extent.first || (uses_end && track > chain.extent.last) {
                return Err(Fault::PROTECTED);
            }
            require(sector == 0xFF || sector < sectors)?;
            require(has_length == (given_length != 0) && given_length <= chain.block_size)?;
        }
        let domain = Domain {
            remaining,
            operation,
            start: start_of(first),
            reads_count_last,
            length: if has_length { given_length } else { chain.block_size },
            ..Domain::default()
        };
        Ok(Target { domain, track, search })
    }

    /// Moves the heads to the track, and finds the record.
    ///
    /// - `target`: the parameters.
    /// - `is_found`: returns true for the identification of the correct record.
    fn go_to_target(&mut self, target: &Target, is_found: impl Fn(&[u8]) -> bool) -> Done {
        self.state.chain.domain = target.domain;
        self.go_to(target.track)?;
        match target.domain.start {
            Start::Index => {}
            Start::Home => {
                if home_address(target.track.0, target.track.1)[1..] != target.search[..4] {
                    return Err(Fault::NO_RECORD);
                }
            }
            Start::Count | Start::Data => {
                // At the end of the track, `next_count` returns an error.
                while let Some(count) = self.next_count()? {
                    if is_found(&count.to_bytes()[..5]) {
                        break;
                    }
                }
            }
        }
        if target.domain.start == Start::Data {
            self.state.position.skip_record();
        }
        debug_assert_ne!(self.state.position.orientation, Orientation::Unknown);
        self.state.chain.has_track = true;
        Ok(UnitStatus::COMPLETE)
    }

    /// Finds a record, and tells the control unit what the next commands do.
    ///
    /// - `data`: the data of the command.
    pub(super) fn locate(&mut self, data: &mut Transfer<'_>) -> Done {
        let parameters: [u8; 16] = Parameters::new(data).read()?;
        self.permits_locate()?;
        let operation = parameters[0] & 0x3F;
        let start = start_of(parameters[0]);
        require(match operation {
            operation::ORIENT | operation::READ_DATA => start != Start::Index,
            operation::WRITE => matches!(start, Start::Count | Start::Data),
            operation::FORMAT => start != Start::Data,
            operation::WRITE_TRACK => start == Start::Count,
            operation::READ_TRACKS => matches!(start, Start::Count | Start::Home),
            operation::READ => true,
            _ => false,
        })?;
        self.permits_operation(operation)?;
        let counts_last = [operation::WRITE, operation::READ];
        let target = self.read_target(&parameters, operation, &counts_last, false)?;
        self.go_to_target(&target, |found| found == target.search)
    }

    /// Finds a record, and tells the control unit what the next commands do. This command has
    /// more operations than [`locate`](Self::locate).
    ///
    /// - `data`: the data of the command.
    pub(super) fn locate_extended(&mut self, data: &mut Transfer<'_>) -> Done {
        self.set_domain(Parameters::new(data), false)
    }

    /// Does the function of [`locate_extended`](Self::locate_extended).
    ///
    /// - `parameters`: the parameters.
    /// - `is_examined`: the program already examined the parameters.
    fn set_domain(&mut self, mut parameters: Parameters<'_, '_>, is_examined: bool) -> Done {
        let first: [u8; 16] = parameters.read()?;
        let [_, extended, l0, l1] = parameters.read()?;
        self.permits_locate()?;
        let is_extended = first[0] & 0x3F == operation::EXTENDED;
        let operation = if is_extended { extended } else { first[0] & 0x3F };
        if !is_examined {
            // The program does not get an error for a start that does not agree with the
            // operation. Hyperion also does not examine this.
            require(if is_extended {
                matches!(
                    operation,
                    operation::WRITE_ANY | operation::READ_ANY | operation::READ_TRACK_SET
                )
            } else {
                extended == 0
                    && matches!(
                        operation,
                        operation::WRITE
                            | operation::FORMAT
                            | operation::WRITE_TRACK
                            | operation::READ_TRACKS
                            | operation::READ
                            | operation::READ_DATA
                    )
            })?;
        }
        self.permits_operation(operation)?;
        let counts_last = [
            operation::WRITE,
            operation::WRITE_ANY,
            operation::READ_ANY,
            operation::READ,
            operation::READ_DATA,
        ];
        let mut target = self.read_target(&first, operation, &counts_last, is_examined)?;
        let length = usize::from(u16::from_be_bytes([l0, l1]));
        let is_track_set = operation == operation::READ_TRACK_SET;
        // The longest additional parameter is the set of tracks.
        let has_correct_length = match length {
            0 => !is_extended,
            1 => is_extended,
            _ => is_track_set && length == 2,
        };
        require(has_correct_length)?;
        let mut set = [0; 2];
        parameters.fill(&mut set[..length])?;
        if is_track_set {
            target.domain.track_set = self.track_set(&target, set, is_examined)?;
        } else if is_extended {
            require(set[0] == 1)?;
            target.domain.reads_count_last = true;
        }
        self.go_to_target(&target, |found| {
            (is_extended && found[4] != 0) || target.search == [0; 5] || found == target.search
        })
    }

    /// Returns the set of tracks for the operation that reads some tracks.
    ///
    /// - `target`: the other parameters.
    /// - `set`: the parameter. The first bit is for the first track.
    /// - `is_examined`: the program already examined the parameters.
    fn track_set(&self, target: &Target, set: [u8; 2], is_examined: bool) -> Done<u16> {
        let set = u16::from_be_bytes(set);
        if !is_examined {
            let is_first = set & 0x8000 != 0;
            require(is_first && set.count_ones() == target.domain.remaining.into())?;
            let heads = self.disk.geometry().heads;
            let (cylinder, head) = target.track;
            let head = head + u16::BITS - 1 - set.trailing_zeros();
            if !self.state.chain.extent.contains((cylinder + head / heads, head % heads)) {
                return Err(Fault::PROTECTED);
            }
        }
        Ok(set)
    }

    /// Does the functions of more than one command.
    ///
    /// - `data`: the data of the command.
    pub(super) fn prefix(&mut self, data: &mut Transfer<'_>) -> Done {
        let first: [u8; PREFIX_LENGTH] = Parameters::new(data).read()?;
        let [format, valid, _, auxiliary, ..] = first;
        require(format <= prefix::SUBSYSTEM)?;
        let is_examined = auxiliary & prefix::IS_EXAMINED != 0;
        let locate = &first[44..];
        if valid & prefix::HAS_EXTENT != 0 {
            let ignores_end = format == prefix::LOCATE
                && locate[0] & 0x3F == operation::EXTENDED
                && matches!(locate[17] & 0x3F, operation::READ_ANY | operation::WRITE_ANY);
            let check = match (is_examined, ignores_end) {
                (true, _) => Check::Skip,
                (false, true) => Check::WithoutEnd,
                (false, false) => Check::Full,
            };
            let extent = first[12..28].try_into().expect("the length is correct");
            self.set_extent(extent, check)?;
        }
        match format {
            prefix::EXTENT => Ok(UnitStatus::COMPLETE),
            prefix::LOCATE => self.set_domain(Parameters::after(locate, data), is_examined),
            _ => self.subsystem_function(Parameters::after(&first[62..], data)),
        }
    }
}
