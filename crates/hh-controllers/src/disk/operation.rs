// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The execution of one command: the selection of the function, and the movement of the heads.

use hh_channel::{Command, Transfer, UnitStatus, code};
use hh_devices::disk::Disk;
use hh_devices::disk::track::{COUNT_LENGTH, Count, END_OF_TRACK, HOME_LENGTH};

use super::DiskState;
use super::chain::{Domain, Follower, TrackAddress, operation};
use super::command;
use super::position::Orientation;
use super::properties::Properties;
use super::sense::Fault;

/// The result of a function.
pub(super) type Done<T = UnitStatus> = Result<T, Fault>;

/// The number of cylinders from which the first bit of a count field is part of the cylinder. On a
/// smaller disk, this bit shows that the record continues on the next track.
const LARGE_DISK: u32 = 0x8000;
/// The bit in the first byte of a count field for a record that continues on the next track.
pub(super) const OVERFLOW: u8 = 0x80;

/// The execution of one command.
pub(super) struct Operation<'a> {
    pub(super) disk: &'a mut Disk,
    pub(super) properties: &'a Properties,
    pub(super) state: &'a mut DiskState,
    pub(super) command: &'a Command,
}

impl Operation<'_> {
    /// Does the command.
    ///
    /// - `data`: the data of the command.
    pub(super) fn run(&mut self, data: &mut Transfer<'_>) -> Done {
        let code = self.command.code;
        if command::resets_index(code) {
            self.state.chain.has_passed_index = false;
        }
        self.check_follower()?;
        let status = self.dispatch(data)?;
        let chain = &mut self.state.chain;
        chain.anchor = chain.anchor.after(code);
        self.finish_domain(data)?;
        Ok(status)
    }

    /// Examines if the command before this one permits this command.
    fn check_follower(&mut self) -> Done<()> {
        let code = self.command.code;
        let chain = &mut self.state.chain;
        let is_correct = match chain.follower {
            Follower::Any => true,
            Follower::Nothing => false,
            // The function itself examines its first data byte.
            Follower::SubsystemFunction => match code {
                command::SUBSYSTEM_FUNCTION => true,
                command::DEFINE_OPERATION => self.properties.control_unit.unit_type == 0x2107,
                _ => false,
            },
            Follower::Message => code == command::READ_MESSAGE,
        };
        let reads_prepared = chain.prepared.is_empty() || code == command::READ_SUBSYSTEM_DATA;
        let reads_set = chain.domain.track_set == 0 || code == command::READ_TRACK;
        if !is_correct || !reads_prepared || !reads_set {
            return Err(Fault::SEQUENCE);
        }
        if chain.follower == Follower::Message {
            chain.follower = Follower::Any;
        }
        Ok(())
    }

    /// Counts the command, if it is part of a locate record domain.
    ///
    /// - `data`: the data of the command.
    fn finish_domain(&mut self, data: &Transfer<'_>) -> Done<()> {
        let code = self.command.code;
        let domain = &mut self.state.chain.domain;
        if !domain.is_active() || command::is_locate(code) {
            return Ok(());
        }
        let chains = data.chains_command();
        // A program that reads any record reads the count fields without a limit.
        let is_free = code == command::READ_COUNT_MULTITRACK
            && chains
            && domain.operation == operation::READ_ANY;
        if !is_free {
            domain.remaining -= 1;
        }
        if domain.is_active() && !chains && code != command::READ_INITIAL_PROGRAM {
            return Err(Fault::INCOMPLETE);
        }
        Ok(())
    }

    /// Selects the function for the command, and calls it.
    ///
    /// - `data`: the data of the command.
    fn dispatch(&mut self, data: &mut Transfer<'_>) -> Done {
        let unit = self.properties.control_unit;
        match self.command.code {
            code::NO_OPERATION => self.no_operation(),
            code::SENSE => self.outside_domain(),
            code::SENSE_IDENTIFIER => self.read_identifier(data),
            command::READ_INITIAL_PROGRAM => self.read_initial_program(data),
            command::READ_DATA | 0x86 | command::READ_DATA_A | command::READ_DATA_B => {
                self.read_data(data)
            }
            command::READ_KEY_AND_DATA | 0x8E => self.read_key_and_data(data),
            command::READ_COUNT | command::READ_COUNT_MULTITRACK => self.read_count(data),
            command::READ_RECORD_ZERO | 0x96 => self.read_record_zero(data),
            command::READ_DEVICE_HOME => self.read_device_home(data),
            command::READ_HOME | 0x9A => self.read_home(data),
            command::READ_RECORD | 0x9E => self.read_record(data),
            command::READ_MULTIPLE => self.read_multiple(data),
            command::READ_TRACK => self.read_track(data),
            command::READ_SECTOR => self.read_sector(data),
            code if command::searches_id(code) => self.search_id(data),
            code if command::searches_key(code) => self.search_key(data),
            command::SEARCH_HOME | 0xB9 => self.search_home(data),
            command::WRITE_HOME => self.write_home(data),
            command::WRITE_DATA => self.write_data(data),
            command::UPDATE_DATA | command::UPDATE_DATA_A | command::UPDATE_DATA_B => {
                self.update_data(data)
            }
            command::WRITE_KEY_AND_DATA => self.write_key_and_data(data),
            command::UPDATE_KEY_AND_DATA => self.update_key_and_data(data),
            command::ERASE => self.erase(data),
            command::WRITE_RECORD_ZERO => self.write_record_zero(data),
            command::WRITE_RECORD | command::WRITE_SPECIAL => self.write_record(data),
            command::WRITE_RECORD_NEXT_TRACK => self.write_record_next_track(data),
            command::SEEK | command::SEEK_CYLINDER | command::SEEK_HEAD => self.seek(data),
            command::RECALIBRATE => self.recalibrate(),
            command::RESTORE => self.restore(),
            command::SET_FILE_MASK => self.set_file_mask(data),
            command::SET_SECTOR => self.set_sector(data),
            command::DEFINE_EXTENT if unit.has_extents() => self.define_extent(data),
            command::LOCATE if unit.has_extents() => self.locate(data),
            command::LOCATE_EXTENDED if unit.has_extended_locate() => self.locate_extended(data),
            command::PREFIX if unit.has_prefix() => self.prefix(data),
            // The 2305 uses this code to read data that have an error.
            command::SUBSYSTEM_FUNCTION if unit.unit_type == 0x2835 => Ok(UnitStatus::COMPLETE),
            command::SUBSYSTEM_FUNCTION if !unit.has_subsystem() => self.seek(data),
            _ => self.control_subsystem(data),
        }
    }

    /// Returns an error if the command is part of a locate record domain.
    pub(super) fn outside_domain(&self) -> Done {
        if self.state.chain.domain.is_active() {
            return Err(Fault::SEQUENCE);
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the command is part of a locate record domain that does not permit it.
    ///
    /// - `is_permitted`: examines the domain.
    pub(super) fn domain_permits(&self, is_permitted: impl FnOnce(&Domain) -> bool) -> Done<()> {
        let domain = &self.state.chain.domain;
        if domain.is_active() && !is_permitted(domain) { Err(Fault::SEQUENCE) } else { Ok(()) }
    }

    /// Returns an error if the control unit needs a track, but the program did not select one.
    pub(super) fn needs_track(&self) -> Done<()> {
        if self.properties.control_unit.needs_seek() && !self.state.chain.has_track {
            return Err(Fault::NO_TRACK);
        }
        Ok(())
    }

    /// Returns an error if the disk is one of the old types, which do not have the command.
    pub(super) fn needs_new_disk(&self) -> Done<()> {
        if matches!(self.device_type(), 0x3380 | 0x3390 | 0x9345) {
            Ok(())
        } else {
            Err(Fault::COMMAND)
        }
    }

    /// Returns the number of the disk type.
    pub(super) fn device_type(&self) -> u16 {
        self.properties.disk_type.family.device_type
    }

    /// Returns the current track.
    pub(super) fn track_address(&self) -> TrackAddress {
        (self.state.position.cylinder, self.state.position.head)
    }

    /// Returns true if the first bit of a count field shows that the record continues on the next
    /// track.
    pub(super) fn has_overflow(&self) -> bool {
        self.properties.cylinders < LARGE_DISK
    }

    /// Returns bytes of the current track.
    ///
    /// - `start`: the position of the first byte.
    /// - `length`: the number of bytes.
    pub(super) fn bytes(&self, start: usize, length: usize) -> Done<&[u8]> {
        self.disk.track().get(start..start + length).ok_or(Fault::EQUIPMENT)
    }

    /// Moves the heads to the start of a track.
    ///
    /// - `track`: the track.
    pub(super) fn go_to(&mut self, (cylinder, head): TrackAddress) -> Done<()> {
        self.disk.select(cylinder, head).map_err(|error| self.state.report(error))?;
        let position = &mut self.state.position;
        (position.cylinder, position.head) = (cylinder, head);
        position.count = Count::default();
        position.orientation = Orientation::Index;
        position.offset = HOME_LENGTH;
        Ok(())
    }

    /// Moves the heads to the start of the current track.
    pub(super) fn go_to_start(&mut self) -> Done<()> {
        self.go_to(self.track_address())
    }

    /// Returns a track after the current one. In a locate record domain, this can be a track of
    /// the next cylinder.
    ///
    /// - `tracks`: the number of tracks to move.
    fn track_after(&self, tracks: u32) -> Done<TrackAddress> {
        let chain = &self.state.chain;
        let heads = self.disk.geometry().heads;
        let (cylinder, head) = self.track_address();
        let head = head + tracks;
        if !chain.domain.is_active() {
            if !chain.mask.permits_next_track() {
                return Err(Fault::PROTECTED);
            }
            if head >= heads {
                return Err(Fault::END_OF_CYLINDER);
            }
        }
        let track = (cylinder + head / heads, head % heads);
        if chain.extent.contains(track) { Ok(track) } else { Err(Fault::PROTECTED) }
    }

    /// Moves the heads to a track after the current one.
    ///
    /// - `tracks`: the number of tracks to move.
    pub(super) fn advance(&mut self, tracks: u32) -> Done<()> {
        let is_overflow = self.state.position.is_overflow;
        let track = self.track_after(tracks).map_err(|fault| fault.imprecise(is_overflow))?;
        self.go_to(track)
    }

    /// Reads the next count field. The result is `None` at the end of the track, but only for the
    /// commands that read complete tracks.
    pub(super) fn next_count(&mut self) -> Done<Option<Count>> {
        let code = self.command.code;
        match self.state.position.orientation {
            Orientation::Unknown => self.go_to_start()?,
            // The command before this one did not find the next track.
            Orientation::End => self.advance(1)?,
            _ => {}
        }
        loop {
            self.state.position.skip_record();
            let bytes = self.bytes(self.state.position.offset, COUNT_LENGTH)?;
            let mut bytes: [u8; COUNT_LENGTH] = bytes.try_into().expect("the length is correct");
            self.state.position.offset += COUNT_LENGTH;
            if bytes == END_OF_TRACK {
                self.state.position.orientation = Orientation::End;
                self.state.position.is_overflow = false;
                if matches!(code, command::READ_TRACK | command::READ_MULTIPLE) {
                    return Ok(None);
                }
                self.pass_index()?;
                continue;
            }
            let has_overflow = self.has_overflow();
            let position = &mut self.state.position;
            position.is_overflow = has_overflow && bytes[0] & OVERFLOW != 0 && bytes[0] != 0xFF;
            if has_overflow {
                bytes[0] &= !OVERFLOW;
            }
            position.count = Count::from_bytes(bytes);
            position.orientation = Orientation::Count;
            if position.count.record != 0 || command::uses_record_zero(code) {
                return Ok(Some(position.count));
            }
        }
    }

    /// Continues after the end of a track: at the start of the same track, or on the next track.
    fn pass_index(&mut self) -> Done<()> {
        let code = self.command.code;
        let chain = &self.state.chain;
        let domain = chain.domain;
        if let Some(track) = domain.first_count
            && command::is_multitrack(code)
            && (domain.remaining == 1
                || matches!(domain.operation, operation::READ_ANY | operation::WRITE_ANY))
        {
            // The last command of the domain reads the first count field again.
            return self.go_to(track);
        }
        let continues = !domain.is_active()
            && command::is_multitrack(code)
            && (command::is_read(code) || command::searches_key(code));
        if command::is_locate(code)
            || code == command::WRITE_RECORD_NEXT_TRACK
            || (chain.has_passed_index && !continues)
        {
            return Err(Fault::NO_RECORD);
        }
        if command::is_multitrack(code) {
            self.advance(1)?;
            if command::searches_id(code) || command::searches_key(code) {
                return Ok(());
            }
        } else {
            self.go_to_start()?;
        }
        self.state.chain.has_passed_index = true;
        Ok(())
    }

    /// Examines if the command is the first one. Only `SUSPEND MULTIPATH RECONNECTION` can be
    /// before it.
    pub(super) fn must_be_first(&self) -> Done<()> {
        self.must_follow(&[])
    }

    /// Examines if the command is the first one, or if it is after one of some commands.
    ///
    /// - `codes`: the codes of the commands.
    pub(super) fn must_follow(&self, codes: &[u8]) -> Done<()> {
        let is_correct = match self.command.previous {
            None => true,
            Some(command::SUSPEND_RECONNECTION) => self.state.chain.commands == 1,
            Some(code) => codes.contains(&code),
        };
        if is_correct { Ok(()) } else { Err(Fault::SEQUENCE) }
    }
}
