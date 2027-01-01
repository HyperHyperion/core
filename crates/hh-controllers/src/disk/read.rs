// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands that read records.

use hh_channel::{Transfer, UnitStatus};
use hh_devices::disk::track::{Count, END_OF_TRACK, home_address};

use super::chain::{Domain, Start, operation};
use super::command;
use super::operation::{Done, Operation};
use super::position::Orientation;
use super::sense::Fault;

impl Operation<'_> {
    /// Gives the next bytes of the track to the program.
    ///
    /// - `length`: the number of bytes.
    /// - `data`: the data of the command.
    fn put_field(&mut self, length: usize, data: &mut Transfer<'_>) -> Done<()> {
        data.put(self.bytes(self.state.position.offset, length)?);
        self.state.position.offset += length;
        Ok(())
    }

    /// Gives the key and the data of the current record to the program.
    ///
    /// - `data`: the data of the command.
    fn put_body(&mut self, data: &mut Transfer<'_>) -> Done<()> {
        self.put_field(self.state.position.count.body_length(), data)?;
        self.state.position.orientation = Orientation::Data;
        Ok(())
    }

    /// Gives the data of the current record to the program.
    ///
    /// - `data`: the data of the command.
    fn put_data(&mut self, data: &mut Transfer<'_>) -> Done<()> {
        let position = &mut self.state.position;
        if position.orientation == Orientation::Count {
            position.offset += usize::from(position.count.key_length);
        }
        self.put_field(self.state.position.count.data_length.into(), data)?;
        self.state.position.orientation = Orientation::Data;
        Ok(())
    }

    /// Gives the other parts of a record that uses more than one track to the program, and ends
    /// the command.
    ///
    /// - `data`: the data of the command.
    fn finish_read(&mut self, data: &mut Transfer<'_>) -> Done {
        while self.state.position.is_overflow {
            self.advance(1)?;
            self.next_count()?;
            self.put_data(data)?;
        }
        Ok(self.data_status())
    }

    /// Returns the status after a command used the data of the current record. A record without
    /// data is the end of a file.
    pub(super) fn data_status(&self) -> UnitStatus {
        if self.state.position.count.data_length == 0 {
            UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION
        } else {
            UnitStatus::COMPLETE
        }
    }

    /// Reads the first record of the disk, which starts an operating system.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_initial_program(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        let chain = &mut self.state.chain;
        if chain.has_extent || chain.has_mask {
            return Err(Fault::SEQUENCE);
        }
        // The program cannot change the extent or the file mask after this command.
        (chain.has_extent, chain.has_mask) = (true, true);
        chain.domain = Domain {
            remaining: 2,
            operation: operation::READ_DATA,
            start: Start::Data,
            ..Domain::default()
        };
        self.go_to((0, 0))?;
        self.next_count()?;
        self.put_data(data)?;
        let chain = &mut self.state.chain;
        (chain.has_initial_program, chain.has_track) = (true, true);
        // The first record cannot continue on the next track.
        Ok(self.data_status())
    }

    /// Reads the data of a record.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        let is_multitrack = command::is_multitrack(self.command.code);
        self.domain_permits(|domain| match domain.operation {
            operation::READ_DATA | operation::READ_ANY => true,
            operation::READ => is_multitrack,
            _ => false,
        })?;
        if !matches!(self.state.position.orientation, Orientation::Count | Orientation::Key) {
            self.next_count()?;
        }
        self.put_data(data)?;
        self.finish_read(data)
    }

    /// Reads the key and the data of a record.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_key_and_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.domain_permits(|domain| domain.permits(&[operation::READ_DATA, operation::READ]))?;
        if self.state.position.orientation != Orientation::Count {
            self.next_count()?;
        }
        self.put_body(data)?;
        self.finish_read(data)
    }

    /// Reads a count field.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_count(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.domain_permits(|domain| match domain.operation {
            operation::READ_DATA | operation::READ_ANY | operation::READ => true,
            operation::WRITE => domain.reads_count_last && domain.remaining == 1,
            _ => false,
        })?;
        let count = self.next_count()?.ok_or(Fault::NO_RECORD)?;
        data.put(&count.to_bytes());
        let track = self.track_address();
        let domain = &mut self.state.chain.domain;
        if domain.reads_count_last {
            domain.first_count.get_or_insert(track);
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Goes to the start of the track for a command that can also use the next track.
    pub(super) fn go_to_index(&mut self) -> Done<()> {
        let is_multitrack = command::is_multitrack(self.command.code);
        if is_multitrack && !self.state.chain.domain.is_active() {
            self.advance(1)
        } else {
            self.go_to_start()
        }
    }

    /// Reads record zero.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_record_zero(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.domain_permits(|domain| match domain.operation {
            operation::READ_DATA => true,
            operation::READ => matches!(domain.start, Start::Home | Start::Index),
            _ => false,
        })?;
        self.go_to_index()?;
        self.put_next_record(data)
    }

    /// Reads the count field, the key and the data of a record.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_record(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.domain_permits(|domain| {
            domain.permits(&[operation::READ_DATA, operation::READ_ANY, operation::READ])
        })?;
        self.put_next_record(data)
    }

    /// Gives the next record to the program.
    ///
    /// - `data`: the data of the command.
    fn put_next_record(&mut self, data: &mut Transfer<'_>) -> Done {
        let count = self.next_count()?.ok_or(Fault::NO_RECORD)?;
        self.put_record(count, data)?;
        self.finish_read(data)
    }

    /// Gives the part of the current record that is on this track to the program.
    ///
    /// - `count`: the count field of the record.
    /// - `data`: the data of the command.
    fn put_record(&mut self, count: Count, data: &mut Transfer<'_>) -> Done<()> {
        data.put(&count.to_bytes());
        self.put_body(data)
    }

    /// Returns an error if the domain does not permit a command that reads the home address.
    fn permits_home(&self) -> Done<()> {
        self.domain_permits(|domain| match domain.operation {
            operation::READ_DATA => true,
            operation::READ => domain.start == Start::Index,
            _ => false,
        })
    }

    /// Reads the home address.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_home(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.permits_home()?;
        self.go_to_index()?;
        let (cylinder, head) = self.track_address();
        data.put(&home_address(cylinder, head));
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the home address with the information about the surface of the disk. All bytes of
    /// this information are zero, but the program that prepares disks needs the command.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_device_home(&mut self, data: &mut Transfer<'_>) -> Done {
        let unit = self.properties.control_unit;
        let is_3880 = unit.unit_type == 0x3880;
        // A 3880 does not have the 3390. But the program for old operating systems uses it.
        let has_command = matches!(self.device_type(), 0x3375 | 0x3380 | 0x3390);
        if !unit.needs_seek() || (is_3880 && !has_command) {
            return Err(Fault::COMMAND);
        }
        self.needs_track()?;
        self.permits_home()?;
        let chain = &self.state.chain;
        if !chain.domain.is_active() && !chain.mask.permits_diagnostics(!is_3880) {
            return Err(Fault::DIAGNOSTIC);
        }
        self.go_to_start()?;
        let start = if self.device_type() == 0x3375 { 18 } else { 19 };
        let (cylinder, head) = self.track_address();
        let mut bytes = [0; 28];
        bytes[start..start + 5].copy_from_slice(&home_address(cylinder, head));
        data.put(&bytes[..start + 9]);
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads all records from the current position to the end of the track.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_multiple(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.outside_domain()?;
        while let Some(count) = self.next_count()? {
            self.put_record(count, data)?;
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads all records of a track. The program must announce this with a locate command.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_track(&mut self, data: &mut Transfer<'_>) -> Done {
        let domain = &mut self.state.chain.domain;
        let operations = [operation::READ_TRACKS, operation::READ_TRACK_SET];
        let previous = self.command.previous;
        let is_next = previous == Some(command::READ_TRACK);
        if !domain.is_active()
            || !domain.permits(&operations)
            || !(is_next || previous.is_some_and(command::is_locate))
        {
            return Err(Fault::SEQUENCE);
        }
        // The zeros before the next bit are the tracks that the program does not read. If the
        // program reads consecutive tracks, there are no bits.
        let skipped = match domain.track_set {
            set if set == 0 || !is_next => 0,
            set => set.leading_zeros(),
        };
        domain.track_set = domain.track_set.checked_shl(skipped + 1).unwrap_or(0);
        if is_next {
            self.advance(skipped + 1)?;
        }
        while let Some(count) = self.next_count()? {
            self.put_record(count, data)?;
        }
        data.put(&END_OF_TRACK);
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the sector of the last record. The disk image has no sectors. Thus the result is
    /// always zero.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_sector(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_sectors()?;
        self.outside_domain()?;
        data.put(&[0]);
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the disk cannot find the position in a track.
    pub(super) fn needs_sectors(&self) -> Done<()> {
        if self.properties.disk_type.family.sectors == 0 { Err(Fault::COMMAND) } else { Ok(()) }
    }
}
