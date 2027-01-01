// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The command codes of the disks.

/// Writes a record that continues on the next track.
pub(super) const WRITE_SPECIAL: u8 = 0x01;
pub(super) const READ_INITIAL_PROGRAM: u8 = 0x02;
pub(super) const WRITE_DATA: u8 = 0x05;
pub(super) const READ_DATA: u8 = 0x06;
pub(super) const SEEK: u8 = 0x07;
pub(super) const READ_DEVICE_HOME: u8 = 0x0A;
pub(super) const SEEK_CYLINDER: u8 = 0x0B;
pub(super) const WRITE_KEY_AND_DATA: u8 = 0x0D;
pub(super) const READ_KEY_AND_DATA: u8 = 0x0E;
pub(super) const ERASE: u8 = 0x11;
pub(super) const READ_COUNT: u8 = 0x12;
pub(super) const RECALIBRATE: u8 = 0x13;
pub(super) const UNCONDITIONAL_RESERVE: u8 = 0x14;
pub(super) const WRITE_RECORD_ZERO: u8 = 0x15;
pub(super) const READ_RECORD_ZERO: u8 = 0x16;
pub(super) const RESTORE: u8 = 0x17;
pub(super) const WRITE_HOME: u8 = 0x19;
pub(super) const READ_HOME: u8 = 0x1A;
pub(super) const SEEK_HEAD: u8 = 0x1B;
pub(super) const WRITE_RECORD: u8 = 0x1D;
pub(super) const READ_RECORD: u8 = 0x1E;
pub(super) const SET_FILE_MASK: u8 = 0x1F;
pub(super) const READ_SECTOR: u8 = 0x22;
pub(super) const SET_SECTOR: u8 = 0x23;
/// Does a function of the subsystem. Some old control units use this code for a seek.
pub(super) const SUBSYSTEM_FUNCTION: u8 = 0x27;
pub(super) const SEARCH_KEY_EQUAL: u8 = 0x29;
pub(super) const SEARCH_KEY_HIGH: u8 = 0x49;
pub(super) const SEARCH_KEY_EQUAL_OR_HIGH: u8 = 0x69;
pub(super) const SEARCH_ID_EQUAL: u8 = 0x31;
pub(super) const SEARCH_ID_HIGH: u8 = 0x51;
pub(super) const SEARCH_ID_EQUAL_OR_HIGH: u8 = 0x71;
pub(super) const SENSE_PATH_GROUP: u8 = 0x34;
pub(super) const SEARCH_HOME: u8 = 0x39;
pub(super) const READ_SUBSYSTEM_DATA: u8 = 0x3E;
pub(super) const RESET_ALLEGIANCE: u8 = 0x44;
pub(super) const LOCATE: u8 = 0x47;
pub(super) const LOCATE_EXTENDED: u8 = 0x4B;
pub(super) const READ_MESSAGE: u8 = 0x4E;
pub(super) const SENSE_SUBSYSTEM: u8 = 0x54;
pub(super) const SUSPEND_RECONNECTION: u8 = 0x5B;
pub(super) const READ_MULTIPLE: u8 = 0x5E;
pub(super) const DEFINE_EXTENT: u8 = 0x63;
pub(super) const READ_CHARACTERISTICS: u8 = 0x64;
pub(super) const UPDATE_DATA: u8 = 0x85;
pub(super) const SET_SUBSYSTEM_MODE: u8 = 0x87;
pub(super) const UPDATE_KEY_AND_DATA: u8 = 0x8D;
pub(super) const READ_COUNT_MULTITRACK: u8 = 0x92;
pub(super) const RELEASE: u8 = 0x94;
pub(super) const WRITE_RECORD_NEXT_TRACK: u8 = 0x9D;
pub(super) const READ_LOG: u8 = 0xA4;
/// IBM does not document the next four codes. They do the same as the codes without the bits
/// hexadecimal 30.
pub(super) const UPDATE_DATA_A: u8 = 0xA5;
pub(super) const UPDATE_DATA_B: u8 = 0xB5;
pub(super) const READ_DATA_A: u8 = 0xA6;
pub(super) const READ_DATA_B: u8 = 0xB6;
pub(super) const SET_PATH_GROUP: u8 = 0xAF;
pub(super) const RESERVE: u8 = 0xB4;
pub(super) const READ_TRACK: u8 = 0xDE;
pub(super) const PREFIX: u8 = 0xE7;
pub(super) const DIAGNOSTIC_CONTROL: u8 = 0xF3;
pub(super) const DEFINE_OPERATION: u8 = 0xF7;
pub(super) const READ_CONFIGURATION: u8 = 0xFA;

/// The bit that lets a command continue on the next track.
const MULTITRACK: u8 = 0x80;

/// Returns the command code without the bit for the next track.
///
/// - `code`: the command code.
pub(super) const fn base(code: u8) -> u8 {
    code & !MULTITRACK
}

/// Returns true if the command continues on the next track.
///
/// - `code`: the command code.
pub(super) const fn is_multitrack(code: u8) -> bool {
    code & MULTITRACK != 0
}

/// Returns true for the commands that read.
///
/// - `code`: the command code.
pub(super) const fn is_read(code: u8) -> bool {
    code & 0x03 == 0x02
}

/// Returns true for the commands that write or search.
///
/// - `code`: the command code.
const fn is_write(code: u8) -> bool {
    code & 0x03 == 0x01
}

/// Returns true for the commands that compare a key.
///
/// - `code`: the command code.
pub(super) const fn searches_key(code: u8) -> bool {
    matches!(base(code), SEARCH_KEY_EQUAL | SEARCH_KEY_HIGH | SEARCH_KEY_EQUAL_OR_HIGH)
}

/// Returns true for the commands that compare the identification of a record.
///
/// - `code`: the command code.
pub(super) const fn searches_id(code: u8) -> bool {
    matches!(base(code), SEARCH_ID_EQUAL | SEARCH_ID_HIGH | SEARCH_ID_EQUAL_OR_HIGH)
}

/// Returns true for the commands that start a locate record domain.
///
/// - `code`: the command code.
pub(super) const fn is_locate(code: u8) -> bool {
    matches!(code, LOCATE | LOCATE_EXTENDED | PREFIX)
}

/// Returns true if a command can use record zero. The other commands start with the next record.
///
/// - `code`: the command code.
pub(super) const fn uses_record_zero(code: u8) -> bool {
    searches_id(code)
        || is_locate(code)
        || base(code) == READ_RECORD_ZERO
        || matches!(code, READ_TRACK | WRITE_RECORD_NEXT_TRACK)
}

/// Returns true if the next search can pass the index of the track one more time.
///
/// - `code`: the command code.
pub(super) const fn resets_index(code: u8) -> bool {
    if is_write(code) {
        !searches_id(code) && !searches_key(code)
    } else if is_read(code) {
        code != READ_COUNT && base(code) != READ_SECTOR
    } else {
        true
    }
}

/// Returns the operation in the sense data for an error after the first part of a record that
/// uses more than one track.
///
/// - `code`: the command code.
pub(super) const fn overflow_operation(code: u8) -> u8 {
    if is_read(code) {
        6
    } else if is_write(code) {
        5
    } else {
        0
    }
}
