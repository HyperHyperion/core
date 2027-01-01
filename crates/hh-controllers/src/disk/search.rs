// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands that move the heads, and the commands that compare a part of the track with data
//! of the program.

use std::cmp::Ordering;

use hh_channel::{Transfer, UnitStatus};
use hh_devices::disk::track::home_address;

use super::chain::{Anchor, FileMask, track_address};
use super::command;
use super::operation::{Done, Operation};
use super::parameters::Parameters;
use super::position::Orientation;
use super::sense::Fault;

/// The bit of a search command that accepts an equal field.
const ACCEPTS_EQUAL: u8 = 0x20;
/// The bit of a search command that accepts a field that is higher than the data of the program.
const ACCEPTS_HIGH: u8 = 0x40;
/// The status of a search that found the field. The channel then skips the next command.
const FOUND: UnitStatus = UnitStatus(UnitStatus::COMPLETE.0 | UnitStatus::MODIFIER.0);

/// The result of a comparison.
struct Comparison {
    /// The order of the field on the disk, compared with the data of the program.
    order: Ordering,
    /// The program supplied data for all bytes of the field.
    is_complete: bool,
}

/// Compares a field on the disk with the data of the program. If the program has less data than
/// the field, the function compares only these bytes.
///
/// - `field`: the field. It has not more than 255 bytes.
/// - `data`: the data of the command.
fn compare(field: &[u8], data: &mut Transfer<'_>) -> Comparison {
    let mut argument = [0; 255];
    let count = data.take(&mut argument[..field.len()]);
    Comparison { order: field[..count].cmp(&argument[..count]), is_complete: count == field.len() }
}

impl Operation<'_> {
    /// Moves the heads to the track that the program supplies.
    ///
    /// - `data`: the data of the command.
    pub(super) fn seek(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        let code = self.command.code;
        let chain = &self.state.chain;
        let is_head = code == command::SEEK_HEAD;
        if is_head && self.properties.control_unit.needs_seek_before_head() && !chain.has_track {
            return Err(Fault::SEQUENCE);
        }
        if !chain.mask.permits_seek(code) {
            return Err(Fault::PROTECTED);
        }
        let [b0, b1, track @ ..] = Parameters::new(data).read::<6>()?;
        let (mut cylinder, head) = track_address(track);
        if is_head {
            cylinder = self.state.position.cylinder;
        }
        // The command with the code 0x27 also sets the sector, which is in the first byte.
        let has_bin = b1 != 0 || (b0 != 0 && code != command::SUBSYSTEM_FUNCTION);
        let geometry = self.disk.geometry();
        if has_bin || cylinder >= geometry.cylinders || head >= geometry.heads {
            return Err(Fault::PARAMETER);
        }
        self.select((cylinder, head))
    }

    /// Moves the heads to a track of the extent.
    ///
    /// - `track`: the track.
    fn select(&mut self, track: (u32, u32)) -> Done {
        if !self.state.chain.extent.contains(track) {
            return Err(Fault::PROTECTED);
        }
        self.go_to(track)?;
        self.state.chain.has_track = true;
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the disk is a new type, which does not have the commands to adjust the
    /// heads.
    fn adjusts_heads(&self) -> Done {
        if self.device_type() == 0x3390 || self.properties.control_unit.has_extended_locate() {
            return Err(Fault::COMMAND);
        }
        self.outside_domain()
    }

    /// Moves the heads to the first track of the disk.
    pub(super) fn recalibrate(&mut self) -> Done {
        self.adjusts_heads()?;
        let mask = self.state.chain.mask;
        if !mask.permits_seek(command::RECALIBRATE) || mask.permits_diagnostics(true) {
            return Err(Fault::PROTECTED);
        }
        self.select((0, 0))
    }

    /// Does nothing. On a real disk, this command adjusts the position of the heads.
    pub(super) fn restore(&mut self) -> Done {
        self.adjusts_heads()
    }

    /// Sets the file mask.
    ///
    /// - `data`: the data of the command.
    pub(super) fn set_file_mask(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        let is_storage_server = self.properties.control_unit.is_storage_server();
        let chain = &mut self.state.chain;
        if chain.has_extent || chain.has_mask {
            return Err(Fault::SEQUENCE);
        }
        let [mask] = Parameters::new(data).read()?;
        chain.mask = FileMask::new(mask, is_storage_server).ok_or(Fault::PARAMETER)?;
        chain.has_mask = true;
        Ok(UnitStatus::COMPLETE)
    }

    /// Waits for a sector on a real disk. The disk image has no sectors. Thus this command does
    /// nothing.
    ///
    /// - `data`: the data of the command.
    pub(super) fn set_sector(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_sectors()?;
        self.outside_domain()?;
        self.needs_track()?;
        Parameters::new(data).read::<1>()?;
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns the status of a search, and records the field that the program found.
    ///
    /// - `comparison`: the result of the comparison.
    /// - `anchor`: the type of the field.
    fn finish_search(&mut self, comparison: &Comparison, anchor: Anchor) -> UnitStatus {
        let code = self.command.code;
        let is_equal = comparison.order.is_eq();
        let base = command::base(code);
        let permits_write = matches!(base, command::SEARCH_ID_EQUAL | command::SEARCH_KEY_EQUAL);
        self.state.chain.anchor =
            if is_equal && comparison.is_complete && permits_write { anchor } else { Anchor::None };
        let is_found = (code & ACCEPTS_EQUAL != 0 && is_equal)
            || (code & ACCEPTS_HIGH != 0 && comparison.order.is_gt());
        if is_found { FOUND } else { UnitStatus::COMPLETE }
    }

    /// Compares the identification of the next record with the data of the program.
    ///
    /// - `data`: the data of the command.
    pub(super) fn search_id(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.outside_domain()?;
        let count = self.next_count()?.ok_or(Fault::NO_RECORD)?;
        let comparison = compare(&count.to_bytes()[..5], data);
        Ok(self.finish_search(&comparison, Anchor::Identifier))
    }

    /// Compares the next key with the data of the program.
    ///
    /// - `data`: the data of the command.
    pub(super) fn search_key(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.outside_domain()?;
        if self.state.position.orientation != Orientation::Count {
            self.next_count()?;
        }
        let length = usize::from(self.state.position.count.key_length);
        self.state.position.orientation = Orientation::Key;
        if length == 0 {
            return Ok(UnitStatus::COMPLETE);
        }
        let comparison = compare(self.bytes(self.state.position.offset, length)?, data);
        self.state.position.offset += length;
        Ok(self.finish_search(&comparison, Anchor::Key))
    }

    /// Compares the home address with the data of the program.
    ///
    /// - `data`: the data of the command.
    pub(super) fn search_home(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.outside_domain()?;
        self.go_to_index()?;
        let (cylinder, head) = self.track_address();
        let comparison = compare(&home_address(cylinder, head)[1..], data);
        if comparison.order.is_ne() {
            return Ok(UnitStatus::COMPLETE);
        }
        if comparison.is_complete {
            self.state.chain.anchor = Anchor::Home;
        }
        Ok(FOUND)
    }
}
