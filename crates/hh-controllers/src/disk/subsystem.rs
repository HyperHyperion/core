// SPDX-License-Identifier: QPL-1.0
// CKDDASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from ckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The commands for the control unit, for the paths, and for the reservation of the disk.

use hh_channel::{Transfer, UnitStatus};

use super::chain::Follower;
use super::command;
use super::operation::{Done, Operation};
use super::parameters::Parameters;
use super::sense::Fault;

/// The functions of the command `PERFORM SUBSYSTEM FUNCTION`.
mod function {
    pub(super) const PREPARE_READ: u8 = 0x18;
    pub(super) const SET_INTERCEPT: u8 = 0x1B;
    pub(super) const SET_CHARACTERISTICS: u8 = 0x1D;
    pub(super) const SET_INTERFACE: u8 = 0xB0;
}

/// The data that the program can prepare for the command `READ SUBSYSTEM DATA`.
mod report {
    pub(super) const PATHS: u8 = 0x00;
    pub(super) const STATISTICS: u8 = 0x01;
    pub(super) const MESSAGE: u8 = 0x03;
    pub(super) const CONFIGURATION: u8 = 0x0E;
    pub(super) const HOSTS: u8 = 0x1C;
    pub(super) const FEATURES: u8 = 0x41;
}

/// The identification of a group of channel paths.
pub(super) type PathGroup = [u8; 11];

impl Operation<'_> {
    /// Does a command for the control unit.
    ///
    /// - `data`: the data of the command.
    pub(super) fn control_subsystem(&mut self, data: &mut Transfer<'_>) -> Done {
        let unit = self.properties.control_unit;
        match self.command.code {
            command::SUBSYSTEM_FUNCTION => self.subsystem_function(Parameters::new(data)),
            command::DEFINE_OPERATION if unit.unit_type == 0x2107 => {
                self.must_follow(&[command::DEFINE_OPERATION, command::READ_SUBSYSTEM_DATA])?;
                self.subsystem_function(Parameters::new(data))
            }
            command::READ_SUBSYSTEM_DATA => self.read_subsystem_data(data),
            command::READ_MESSAGE => self.read_message(data),
            command::READ_CHARACTERISTICS => self.read_characteristics(data),
            command::READ_CONFIGURATION if unit.has_subsystem() => {
                self.outside_domain()?;
                data.put(&self.properties.configuration());
                Ok(UnitStatus::COMPLETE)
            }
            command::SENSE_SUBSYSTEM if unit.has_subsystem() => self.sense_subsystem(data),
            command::READ_LOG => {
                self.follows_description()?;
                data.put(&[0; 32]);
                Ok(UnitStatus::COMPLETE)
            }
            command::SET_SUBSYSTEM_MODE if unit.has_cache_control() => self.set_mode(data),
            command::DIAGNOSTIC_CONTROL => self.control_diagnostics(data),
            command::SUSPEND_RECONNECTION => {
                self.needs_new_disk()?;
                self.outside_domain()
            }
            command::SENSE_PATH_GROUP => self.sense_path_group(data),
            command::SET_PATH_GROUP => self.set_path_group(data),
            command::RESET_ALLEGIANCE if unit.has_subsystem() => self.reset_allegiance(data),
            command::RESERVE => self.reserve(),
            command::UNCONDITIONAL_RESERVE => {
                let is_available = match self.device_type() {
                    0x3350 => unit.unit_type == 0x3880,
                    device_type => matches!(device_type, 0x3375 | 0x3380 | 0x3390 | 0x9345),
                };
                if is_available { self.reserve() } else { Err(Fault::COMMAND) }
            }
            command::RELEASE => self.release(),
            _ => Err(Fault::COMMAND),
        }
    }

    /// Does nothing. But a locate record domain does not permit this command, except after the
    /// read of the initial program.
    pub(super) fn no_operation(&mut self) -> Done {
        if self.command.previous == Some(command::READ_INITIAL_PROGRAM) {
            return Ok(UnitStatus::COMPLETE);
        }
        self.outside_domain()
    }

    /// Reads the types of the control unit and of the disk.
    ///
    /// - `data`: the data of the command.
    pub(super) fn read_identifier(&mut self, data: &mut Transfer<'_>) -> Done {
        if self.properties.identifier.is_empty() {
            return Err(Fault::COMMAND);
        }
        self.outside_domain()?;
        data.put(&self.properties.identifier);
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the device characteristics.
    ///
    /// - `data`: the data of the command.
    fn read_characteristics(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        self.needs_new_disk()?;
        data.put(&self.properties.characteristics());
        Ok(UnitStatus::COMPLETE)
    }

    /// Returns an error if the command is not the first one and not after a command that
    /// describes the disk.
    fn follows_description(&self) -> Done<()> {
        self.outside_domain()?;
        self.must_follow(&[command::READ_CHARACTERISTICS, command::READ_CONFIGURATION])
    }

    /// Reads the status of the subsystem.
    ///
    /// - `data`: the data of the command.
    fn sense_subsystem(&mut self, data: &mut Transfer<'_>) -> Done {
        self.follows_description()?;
        data.put(&self.properties.subsystem_status());
        if self.properties.control_unit.unit_type != 0x2107 {
            self.state.chain.follower = Follower::Nothing;
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Does a function of the subsystem.
    ///
    /// - `parameters`: the parameters.
    pub(super) fn subsystem_function(&mut self, mut parameters: Parameters<'_, '_>) -> Done {
        self.outside_domain()?;
        let [function, flags] = parameters.read()?;
        let chain = &mut self.state.chain;
        if chain.follower == Follower::SubsystemFunction {
            if function != function::PREPARE_READ {
                return Err(Fault::SEQUENCE);
            }
            chain.follower = Follower::Any;
        }
        match function {
            function::PREPARE_READ => {
                let parameters = parameters.read()?;
                if flags != 0 {
                    return Err(Fault::PARAMETER);
                }
                self.state.chain.prepared = self.prepare_report(parameters)?;
            }
            function::SET_INTERCEPT => {
                self.must_be_first()?;
                if flags != 0 {
                    return Err(Fault::PARAMETER);
                }
                if self.command.chains {
                    return Err(Fault::SEQUENCE);
                }
                self.state.is_intercepted = true;
            }
            function::SET_CHARACTERISTICS => {
                // The function has no effect. Thus the characteristics are not important.
                parameters.read::<64>()?;
                if flags != 0 {
                    return Err(Fault::PARAMETER);
                }
            }
            function::SET_INTERFACE => {
                parameters.read::<2>()?;
                if flags & 0xFE != 0 {
                    return Err(Fault::PARAMETER);
                }
                let mut nodes = self.interface_nodes();
                if flags & 1 != 0 {
                    nodes.truncate(32);
                }
                self.state.chain.prepared = nodes;
            }
            _ => return Err(Fault::PARAMETER),
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Makes the data for the command `READ SUBSYSTEM DATA`.
    ///
    /// - `parameters`: the parameters from byte 2. They are four zeros or an address, the code
    ///   of the report, the type, and the identification of a message.
    fn prepare_report(&self, parameters: [u8; 10]) -> Done<Vec<u8>> {
        let [a0, a1, a2, a3, code, kind, message @ ..] = parameters;
        let is_correct = match code {
            report::STATISTICS => {
                matches!(kind, 0 | 0xFF) && message[0] <= 1 && message[1..] == [0; 3]
            }
            report::MESSAGE => kind == 0,
            _ => kind == 0 && message == [0; 4],
        };
        let has_address = code == report::HOSTS;
        if !is_correct || [a0, a1] != [0; 2] || (!has_address && [a2, a3] != [0; 2]) {
            return Err(Fault::PARAMETER);
        }
        match code {
            report::PATHS => {
                let is_enhanced = self.properties.control_unit.is_3990_model_6();
                let mut bytes = vec![0; if is_enhanced { 24 } else { 16 }];
                // The storage path is attached, and it has one channel path.
                bytes[..2].copy_from_slice(&[0xC0, 0x80]);
                if let Some(paths) = bytes.get_mut(16) {
                    *paths = 1;
                }
                Ok(bytes)
            }
            report::STATISTICS => {
                let mut bytes = vec![0; if message[0] == 0 { 96 } else { 192 }];
                bytes[1] = self.properties.device_number() as u8;
                bytes[94..96].copy_from_slice(&self.properties.subsystem().to_be_bytes());
                Ok(bytes)
            }
            report::MESSAGE => {
                // There is no message. Some operating systems do not accept the longer answer
                // that a 3990 model 6 has.
                let [m0, m1, m2, m3] = message;
                Ok(vec![0, 9, 0, 0, m0, m1, m2, m3, 0])
            }
            report::CONFIGURATION => Ok(vec![0; 512]),
            report::HOSTS => {
                // One empty description with 32 bytes, after a header of 20 bytes.
                let mut bytes = vec![0; 52];
                bytes[17..20].copy_from_slice(&[32, 0, 1]);
                Ok(bytes)
            }
            report::FEATURES => Ok(vec![0; 256]),
            _ => Err(Fault::PARAMETER),
        }
    }

    /// Makes the descriptions of the interface of the subsystem.
    fn interface_nodes(&self) -> Vec<u8> {
        let mut bytes = vec![0; 96];
        let text = format!("00{:04X}   HRCZZ000000000001", self.properties.control_unit.unit_type);
        self.properties.describe_node(&mut bytes[..32], [0, 0, 1, 0], &text);
        let ranges: [u32; 4] = [0x4101_0000, 0x4101_0001, 0x4101_0010, 0x4101_0011];
        for (field, limit) in bytes[40..56].chunks_mut(4).zip(ranges) {
            field.copy_from_slice(&limit.to_be_bytes());
        }
        bytes
    }

    /// Reads the data that a function of the subsystem prepared.
    ///
    /// - `data`: the data of the command.
    fn read_subsystem_data(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        let chain = &mut self.state.chain;
        if chain.prepared.is_empty() {
            return Err(Fault::SEQUENCE);
        }
        data.put(&std::mem::take(&mut chain.prepared));
        chain.follower = Follower::SubsystemFunction;
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the identification of a message. The program can use it to read the message.
    ///
    /// - `data`: the data of the command.
    fn read_message(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        let previous = self.command.previous;
        if !matches!(
            previous,
            None | Some(command::SUBSYSTEM_FUNCTION | command::SET_SUBSYSTEM_MODE)
        ) {
            return Err(Fault::SEQUENCE);
        }
        data.put(&[0xFF; 4]);
        self.state.chain.follower = Follower::Nothing;
        Ok(UnitStatus::COMPLETE)
    }

    /// Changes the operation of the cache. The cache of this program does not depend on it.
    ///
    /// - `data`: the data of the command.
    fn set_mode(&mut self, data: &mut Transfer<'_>) -> Done {
        self.outside_domain()?;
        self.must_be_first()?;
        let [first, second] = Parameters::new(data).read()?;
        let asks_for_message = first & 0x01 != 0;
        // The functions are for the cache, for fast writes to the cache, for the storage that
        // keeps its data, and for the cache of records. The slow functions can cause a message.
        let functions: [(u8, &[u8]); 4] = [
            (first >> 5, &[2, 3, 4]),
            (first >> 2 & 7, &[4]),
            (second >> 5, &[2, 4, 5]),
            (second >> 3 & 3, &[]),
        ];
        let count = functions.iter().filter(|(function, _)| *function != 0).count();
        let is_slow = functions.iter().any(|(function, slow)| slow.contains(function));
        if first & 0x02 != 0 || second & 0x07 != 0 || count > 1 || (asks_for_message && !is_slow) {
            return Err(Fault::PARAMETER);
        }
        self.state.chain.follower =
            if asks_for_message { Follower::Message } else { Follower::Nothing };
        Ok(UnitStatus::COMPLETE)
    }

    /// Examines a diagnostic command. Only the query is available, and it has no effect.
    ///
    /// - `data`: the data of the command.
    fn control_diagnostics(&mut self, data: &mut Transfer<'_>) -> Done {
        const QUERY: u8 = 0x12;
        if std::mem::take(&mut self.state.is_intercepted) {
            return Err(Fault::INTERCEPTED);
        }
        let [function, _, z0, z1] = Parameters::new(data).read()?;
        self.outside_domain()?;
        if (function, z0, z1) != (QUERY, 0, 0) {
            return Err(Fault::PARAMETER);
        }
        if self.state.chain.mask.is_usual() {
            return Err(Fault::DIAGNOSTIC);
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Reads the identification of the path group.
    ///
    /// - `data`: the data of the command.
    fn sense_path_group(&mut self, data: &mut Transfer<'_>) -> Done {
        /// The bits that tell that the disk is reserved.
        const RESERVED: u8 = 0x30;
        self.needs_new_disk()?;
        self.must_be_first()?;
        data.put(&[if self.state.is_reserved { RESERVED } else { 0 }]);
        data.put(&self.state.path_group);
        self.state.chain.follower = Follower::Nothing;
        Ok(UnitStatus::COMPLETE)
    }

    /// Changes the identification of the path group.
    ///
    /// - `data`: the data of the command.
    fn set_path_group(&mut self, data: &mut Transfer<'_>) -> Done {
        /// Two bits select the function: 0 to make a group, 1 and 2 to remove the path from it.
        const FUNCTION: u8 = 0x60;
        self.needs_new_disk()?;
        self.must_be_first()?;
        let [function, group @ ..]: [u8; 12] = Parameters::new(data).read()?;
        let none = PathGroup::default();
        let current = self.state.path_group;
        if function & FUNCTION == FUNCTION
            || function & !(FUNCTION | 0x80) != 0
            || group == none
            || (current != none && current != group)
        {
            return Err(Fault::PARAMETER);
        }
        self.state.path_group = if function & FUNCTION == 0 { group } else { none };
        self.state.chain.follower = Follower::Nothing;
        Ok(UnitStatus::COMPLETE)
    }

    /// Removes the connection of the disk to a path. There is only one path. Thus the command
    /// only reports the state.
    ///
    /// - `data`: the data of the command.
    fn reset_allegiance(&mut self, data: &mut Transfer<'_>) -> Done {
        self.must_be_first()?;
        let mut bytes = [0; 32];
        bytes[0] = if self.state.is_reserved { 0x90 } else { 0x80 };
        bytes[1] = 0x20;
        bytes[5..16].copy_from_slice(&self.state.path_group);
        data.put(&bytes);
        Ok(UnitStatus::COMPLETE)
    }

    /// Reserves the disk for this system. The control unit then sends the sense data.
    fn reserve(&mut self) -> Done {
        self.outside_domain()?;
        self.must_be_first()?;
        self.disk.reserve().map_err(|error| self.state.report(error))?;
        self.state.is_reserved = true;
        Ok(UnitStatus::COMPLETE)
    }

    /// Releases the disk. The control unit then sends the sense data.
    fn release(&mut self) -> Done {
        self.outside_domain()?;
        let chain = &self.state.chain;
        if chain.has_extent || chain.has_mask {
            return Err(Fault::SEQUENCE);
        }
        self.disk.release().map_err(|error| self.state.report(error))?;
        self.state.is_reserved = false;
        Ok(UnitStatus::COMPLETE)
    }
}
