// SPDX-License-Identifier: QPL-1.0
// TAPECCWS.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright TurboHercules, SAS 2011
// Translated to Rust from tapeccws.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The command codes of the tape drives.

pub(super) use hh_channel::code::{NO_OPERATION, SENSE, SENSE_IDENTIFIER};

pub(super) const TEST: u8 = 0x00;
pub(super) const WRITE: u8 = 0x01;
pub(super) const READ: u8 = 0x02;
/// Reads the next block. The 3590 has a different command for the initial program.
pub(super) const READ_FORWARD: u8 = 0x06;
pub(super) const REWIND: u8 = 0x07;
/// Reads the block before the current position. The bytes have their usual sequence.
pub(super) const READ_PREVIOUS: u8 = 0x0A;
pub(super) const READ_BACKWARD: u8 = 0x0C;
pub(super) const REWIND_UNLOAD: u8 = 0x0F;
pub(super) const READ_BUFFER: u8 = 0x12;
pub(super) const ERASE_GAP: u8 = 0x17;
pub(super) const WRITE_MARK: u8 = 0x1F;
pub(super) const READ_BLOCK_NUMBER: u8 = 0x22;
pub(super) const READ_LOG: u8 = 0x24;
pub(super) const BACKWARD_BLOCK: u8 = 0x27;
pub(super) const BACKWARD_FILE: u8 = 0x2F;
pub(super) const SENSE_PATH_GROUP: u8 = 0x34;
pub(super) const FORWARD_BLOCK: u8 = 0x37;
pub(super) const READ_SUBSYSTEM_DATA: u8 = 0x3E;
pub(super) const FORWARD_FILE: u8 = 0x3F;
pub(super) const SYNCHRONIZE: u8 = 0x43;
pub(super) const READ_MESSAGE: u8 = 0x4E;
pub(super) const LOCATE: u8 = 0x4F;
pub(super) const SUSPEND_RECONNECTION: u8 = 0x5B;
pub(super) const READ_CHARACTERISTICS: u8 = 0x64;
pub(super) const SUBSYSTEM_FUNCTION: u8 = 0x77;
pub(super) const ERASE_ALL: u8 = 0x97;
pub(super) const LOAD_DISPLAY: u8 = 0x9F;
pub(super) const READ_AND_RESET_LOG: u8 = 0xA4;
pub(super) const SET_PATH_GROUP: u8 = 0xAF;
pub(super) const ASSIGN: u8 = 0xB7;
pub(super) const MEDIUM_SENSE: u8 = 0xC2;
/// Writes each block to the medium before the command ends. The old drives use this code for a
/// density.
pub(super) const WRITE_IMMEDIATELY: u8 = 0xC3;
pub(super) const UNASSIGN: u8 = 0xC7;
pub(super) const MODE_SENSE: u8 = 0xCF;
pub(super) const SET_MODE: u8 = 0xDB;
pub(super) const CONTROL_ACCESS: u8 = 0xE3;
pub(super) const READ_CONFIGURATION: u8 = 0xFA;
