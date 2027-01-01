// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands that write.

use hh_channel::{Transfer, UnitStatus};
use hh_devices::disk::track::{COUNT_LENGTH, Count, END_OF_TRACK};

use super::chain::{Anchor, Start, operation};
use super::command;
use super::operation::{Done, OVERFLOW, Operation};
use super::position::Orientation;
use super::sense::Fault;

/// The length of the data in the usual record zero.
const RECORD_ZERO_LENGTH: u16 = 8;

/// The fields of a record that a command writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fields {
    Data,
    KeyAndData,
}

impl Operation<'_> {
    /// Returns an error if the program did not find the correct part of the track, or if the file
    /// mask does not permit the command. In a locate record domain, only the mask is important.
    ///
    /// - `anchors`: the parts after which the command can write.
    /// - `is_permitted`: the file mask permits the command.
    fn permits_write(&self, anchors: &[Anchor], is_permitted: bool) -> Done<()> {
        let chain = &self.state.chain;
        let has_position = chain.domain.is_active() || anchors.contains(&chain.anchor);
        if has_position && is_permitted { Ok(()) } else { Err(Fault::SEQUENCE) }
    }

    /// Writes the next bytes of the track. Zeros replace the data that the program does not have.
    ///
    /// - `length`: the number of bytes.
    /// - `data`: the data of the command.
    fn take_field(&mut self, length: usize, data: &mut Transfer<'_>) -> Done<()> {
        let start = self.state.position.offset;
        let field = self.disk.change(start..start + length)?;
        let count = data.take(field);
        field[count..].fill(0);
        self.state.position.offset += length;
        Ok(())
    }

    /// Writes the data of the current record, or its key and its data. Then the function writes the
    /// other parts of a record that uses more than one track.
    ///
    /// - `fields`: the fields to write.
    /// - `data`: the data of the command.
    fn write_fields(&mut self, fields: Fields, data: &mut Transfer<'_>) -> Done {
        let position = &mut self.state.position;
        match (position.orientation, fields) {
            (Orientation::Count, Fields::KeyAndData) => {
                self.take_field(self.state.position.count.key_length.into(), data)?;
            }
            (Orientation::Count, Fields::Data) => {
                position.offset += usize::from(position.count.key_length);
            }
            (Orientation::Key, Fields::Data) => {}
            _ => return Err(Fault::SEQUENCE),
        }
        loop {
            self.take_field(self.state.position.count.data_length.into(), data)?;
            self.state.position.orientation = Orientation::Data;
            if !self.state.position.is_overflow {
                return Ok(UnitStatus::COMPLETE);
            }
            self.advance(1)?;
            self.next_count()?;
            self.state.position.offset += usize::from(self.state.position.count.key_length);
        }
    }

    /// Writes the end of the track at the current position.
    fn end_track(&mut self) -> Done<()> {
        let start = self.state.position.offset;
        self.disk.change(start..start + END_OF_TRACK.len())?.copy_from_slice(&END_OF_TRACK);
        Ok(())
    }

    /// Reads a count field from the program, and examines if the track has sufficient space for
    /// the record and the end of the track. The record replaces the records after the current one.
    ///
    /// - `data`: the data of the command.
    fn take_count(&mut self, data: &mut Transfer<'_>) -> Done<Count> {
        self.state.position.skip_record();
        let mut bytes = [0; COUNT_LENGTH];
        data.take(&mut bytes);
        let count = Count::from_bytes(bytes);
        let length = COUNT_LENGTH + count.body_length() + END_OF_TRACK.len();
        if self.state.position.offset + length >= self.disk.geometry().track_size {
            return Err(Fault::INVALID_TRACK);
        }
        Ok(count)
    }

    /// Writes a record, and removes all records after it.
    ///
    /// - `is_overflow`: the record continues on the next track.
    /// - `data`: the data of the command.
    fn take_record(&mut self, is_overflow: bool, data: &mut Transfer<'_>) -> Done {
        let count = self.take_count(data)?;
        let mut bytes = count.to_bytes();
        if is_overflow {
            bytes[0] |= OVERFLOW;
        }
        let start = self.state.position.offset;
        self.disk.change(start..start + COUNT_LENGTH)?.copy_from_slice(&bytes);
        self.state.position.offset += COUNT_LENGTH;
        self.take_field(count.body_length(), data)?;
        self.end_track()?;
        let position = &mut self.state.position;
        position.count = count;
        position.is_overflow = is_overflow;
        if !self.state.chain.domain.is_active() {
            self.state.chain.anchor = Anchor::Record;
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Writes the home address. The disk image already contains it. Thus this command only moves
    /// the heads to the start of the track.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_home(&mut self, data: &mut Transfer<'_>) -> Done {
        self.needs_track()?;
        self.domain_permits(|domain| {
            domain.operation == operation::FORMAT && domain.start == Start::Home
        })?;
        if !self.state.chain.mask.permits_all_writes() {
            return Err(Fault::PROTECTED);
        }
        self.go_to_start()?;
        let length = match self.device_type() {
            0x3340 => 7,
            0x3350 => 11,
            _ => 5,
        };
        data.take(&mut [0; 11][..length]);
        self.state.chain.anchor = Anchor::Home;
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the length of the record is not the one in the locate command. Without
    /// a domain, the result is correct.
    ///
    /// - `fields`: the fields that the command writes.
    fn check_length(&self, fields: Fields) -> Done<()> {
        let chain = &self.state.chain;
        if !chain.domain.is_active() || chain.converts_lengths() {
            return Ok(());
        }
        let count = self.state.position.count;
        let is_record_zero = count.record == 0 && chain.domain.operation == operation::WRITE_TRACK;
        let (length, expected) = match fields {
            Fields::KeyAndData => (count.body_length(), chain.domain.length),
            Fields::Data if is_record_zero => (count.data_length.into(), RECORD_ZERO_LENGTH),
            Fields::Data => (count.data_length.into(), chain.domain.length),
        };
        if length == usize::from(expected) { Ok(()) } else { Err(Fault::INVALID_TRACK) }
    }

    /// Writes the record that the program found.
    ///
    /// - `anchors`: the parts after which the command can write.
    /// - `fields`: the fields to write.
    /// - `data`: the data of the command.
    fn write_found(&mut self, anchors: &[Anchor], fields: Fields, data: &mut Transfer<'_>) -> Done {
        self.permits_write(anchors, self.state.chain.mask.permits_data())?;
        self.domain_permits(|domain| match domain.operation {
            operation::WRITE_TRACK => true,
            operation::WRITE => domain.is_last_write(),
            _ => false,
        })?;
        self.write_checked(fields, data)
    }

    /// Writes the current record, if its length is correct.
    ///
    /// - `fields`: the fields to write.
    /// - `data`: the data of the command.
    fn write_checked(&mut self, fields: Fields, data: &mut Transfer<'_>) -> Done {
        self.check_length(fields)?;
        if self.state.position.count.data_length == 0 {
            return Ok(self.data_status());
        }
        self.write_fields(fields, data)
    }

    /// Writes the data of the record that the program found.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_data(&mut self, data: &mut Transfer<'_>) -> Done {
        let status = self.write_found(&[Anchor::Identifier, Anchor::Key], Fields::Data, data)?;
        let domain = &self.state.chain.domain;
        // If the program writes only record zero of a track, it removes the other records.
        if domain.remaining == 1
            && domain.operation == operation::WRITE_TRACK
            && self.state.position.count.record == 0
        {
            self.end_track()?;
        }
        Ok(status)
    }

    /// Writes the key and the data of the record that the program found.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_key_and_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.write_found(&[Anchor::Identifier], Fields::KeyAndData, data)
    }

    /// Goes to the next record, and writes it. The program must announce this with a locate
    /// command.
    ///
    /// - `operations`: the operations that permit the command.
    /// - `fields`: the fields to write.
    /// - `data`: the data of the command.
    fn update(&mut self, operations: &[u8], fields: Fields, data: &mut Transfer<'_>) -> Done {
        let domain = &self.state.chain.domain;
        if !domain.is_active() || !domain.permits(operations) {
            return Err(Fault::SEQUENCE);
        }
        let position = &self.state.position;
        if position.orientation != Orientation::Count || position.count.record == 0 {
            self.next_count()?;
        }
        self.write_checked(fields, data)
    }

    /// Writes the data of the next record.
    ///
    /// - `data`: the data of the command.
    pub(super) fn update_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.update(&[operation::WRITE, operation::WRITE_ANY], Fields::Data, data)
    }

    /// Writes the key and the data of the next record.
    ///
    /// - `data`: the data of the command.
    pub(super) fn update_key_and_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.update(&[operation::WRITE], Fields::KeyAndData, data)
    }

    /// Returns an error if the program cannot replace the records after the current one.
    ///
    /// - `operations`: the operations that permit the command in a locate record domain.
    fn permits_record(&self, operations: &[u8]) -> Done<()> {
        let anchors = [Anchor::Identifier, Anchor::Key, Anchor::Record];
        self.permits_write(&anchors, self.state.chain.mask.permits_records())?;
        self.domain_permits(|domain| domain.permits(operations))
    }

    /// Removes all records after the current one.
    ///
    /// - `data`: the data of the command, which have the format of a record.
    pub(super) fn erase(&mut self, data: &mut Transfer<'_>) -> Done {
        self.permits_record(&[operation::WRITE_TRACK])?;
        let count = self.take_count(data)?;
        self.end_track()?;
        // The disk reads the record from the program, but does not write it.
        data.take_all(count.body_length());
        Ok(UnitStatus::COMPLETE)
    }

    /// Writes record zero after the home address, and removes all other records of the track.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_record_zero(&mut self, data: &mut Transfer<'_>) -> Done {
        self.permits_write(&[Anchor::Home], self.state.chain.mask.permits_all_writes())?;
        self.domain_permits(|domain| {
            domain.operation == operation::FORMAT
                && matches!(domain.start, Start::Home | Start::Index)
        })?;
        self.take_record(false, data)
    }

    /// Writes a record after the current one, and removes the records after it.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_record(&mut self, data: &mut Transfer<'_>) -> Done {
        self.permits_record(&[operation::FORMAT, operation::WRITE_TRACK])?;
        let is_special = self.command.code == command::WRITE_SPECIAL;
        // The new disks do not have records that use more than one track.
        if is_special && matches!(self.device_type(), 0x3380 | 0x3390) {
            return Err(Fault::SEQUENCE);
        }
        self.take_record(is_special && self.has_overflow(), data)
    }

    /// Writes a record after record zero of the next track, and removes the records after it.
    ///
    /// - `data`: the data of the command.
    pub(super) fn write_record_next_track(&mut self, data: &mut Transfer<'_>) -> Done {
        let domain = &self.state.chain.domain;
        let follows_record = matches!(
            self.command.previous,
            Some(command::WRITE_RECORD | command::WRITE_RECORD_NEXT_TRACK)
        );
        if !domain.is_active() || !domain.permits(&[operation::FORMAT]) || !follows_record {
            return Err(Fault::SEQUENCE);
        }
        self.advance(1)?;
        self.next_count()?;
        self.take_record(false, data)
    }
}
