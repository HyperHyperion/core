// SPDX-License-Identifier: QPL-1.0
// IPL.C        (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2024
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from ipl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The initial program load.
//!
//! The load resets the machine, reads 24 bytes from a device to the address zero, and lets the
//! channel continue with the two commands in these bytes. Then the CPU starts with the PSW in
//! the first 8 bytes.
//!
//! The service processor can also load a program from files of the host.

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hh_channel::{
    ChannelStatus, Outcome, PathControl, PathFlags, Request, RequestFlags, StatusFlags, StatusWord,
    Subchannel, UnitStatus,
};
use hh_processor::Restart;
use hh_processor::system::LoadDevice;
use hh_storage::KeyBlock;

use crate::architecture::Architecture;
use crate::machine::{Machine, MachineError};

/// The first command of each load: read 24 bytes to the address zero, and continue with the
/// command after it. A different length is not an error.
const FIRST_COMMAND: u64 = 0x0200_0000_6000_0018;
/// The place where ESA/390 stores the identification of the device. An S/370 PSW in EC mode
/// uses the same place.
const DEVICE: u64 = 0xB8;
/// The maximum time for the channel program.
const LIMIT: Duration = Duration::from_secs(60);

/// The data that the operator gives for an initial program load.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// The address of the CPU that starts.
    pub cpu: u16,
    /// Clears main storage and all registers first.
    pub clear: bool,
    /// The initial values of the general registers, for a program that has a parameter.
    pub registers: Option<[u32; 16]>,
}

/// The reason why an initial program load was not successful.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// The machine has no CPU with this address.
    NoCpu(u16),
    /// The machine has no device with this number, or the device is not operational.
    NoDevice(u16),
    /// The channel program did not end in the permitted time.
    Time,
    /// The channel program ended with an error.
    Device {
        /// The status of the device.
        unit: UnitStatus,
        /// The status of the channel.
        channel: ChannelStatus,
        /// The first bytes of the sense data. They are zero if the device had none.
        sense: [u8; 4],
    },
    /// The program started with a PSW that is not valid.
    Psw([u8; 8]),
    /// Main storage does not contain this address.
    Storage(u64),
    /// The machine could not do the reset.
    Reset(MachineError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCpu(address) => write!(f, "CPU {address} does not exist"),
            Self::NoDevice(number) => write!(f, "device {number:04X} is not operational"),
            Self::Time => write!(f, "the device did not end the channel program"),
            Self::Device { unit, channel, sense } => write!(
                f,
                "the device ended with status {:02X}{:02X} and sense {:08X}",
                unit.0,
                channel.0,
                u32::from_be_bytes(*sense)
            ),
            Self::Psw(psw) => write!(f, "the PSW {:016X} is not valid", u64::from_be_bytes(*psw)),
            Self::Storage(address) => write!(f, "main storage has no address {address:X}"),
            Self::Reset(error) => error.fmt(f),
        }
    }
}

impl Error for LoadError {}

impl From<MachineError> for LoadError {
    fn from(error: MachineError) -> Self {
        Self::Reset(error)
    }
}

/// A part of a program for the service processor to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// The absolute address of the first byte.
    pub address: u64,
    /// The contents.
    pub bytes: Vec<u8>,
}

impl Machine {
    /// Examines the CPU of an initial program load, and resets the machine.
    ///
    /// - `options`: see [`LoadOptions`].
    fn begin_load(&mut self, options: LoadOptions) -> Result<(), LoadError> {
        if usize::from(options.cpu) >= self.cpus().len() {
            return Err(LoadError::NoCpu(options.cpu));
        }
        if options.clear { self.reset_clear() } else { self.reset() }?;
        self.cpus_mut()[usize::from(options.cpu)].initial_reset();
        Ok(())
    }

    /// Starts the CPU with the PSW at the address zero.
    ///
    /// - `options`: see [`LoadOptions`].
    /// - `psw`: the PSW, for an error message.
    fn finish_load(&mut self, options: LoadOptions, psw: [u8; 8]) -> Result<(), LoadError> {
        let processor = &mut self.cpus_mut()[usize::from(options.cpu)];
        for (register, value) in options.registers.into_iter().flatten().enumerate() {
            processor.set_general_register(register, value.into());
        }
        if processor.load_initial_psw() { Ok(()) } else { Err(LoadError::Psw(psw)) }
    }

    /// Writes a part of a program to main storage.
    ///
    /// - `image`: the part.
    pub fn store_image(&mut self, image: &Image) -> Result<(), LoadError> {
        const KEY_BLOCK: u64 = 0x1000;
        let Image { address, bytes } = image;
        let end = address.saturating_add(bytes.len() as u64);
        if end > self.storage().size() {
            return Err(LoadError::Storage(end - 1));
        }
        // The range is in main storage.
        let _ = self.storage().write(*address, bytes);
        for block in (address & !(KEY_BLOCK - 1)..end).step_by(KEY_BLOCK as usize) {
            self.storage().keys().record_access(block, KeyBlock::FourK, true);
        }
        Ok(())
    }

    /// Does an initial program load from the service processor, and starts one CPU. The program
    /// does not come from a device. See [`Machine::load`].
    ///
    /// - `images`: the parts of the program. One of them contains the PSW at the address zero.
    /// - `options`: see [`LoadOptions`].
    pub fn load_images(&mut self, images: &[Image], options: LoadOptions) -> Result<(), LoadError> {
        self.begin_load(options)?;
        self.system().set_load_device(None);
        images.iter().try_for_each(|image| self.store_image(image))?;
        self.finish_load(options, self.initial_psw())
    }

    /// Returns the PSW at the address zero.
    fn initial_psw(&self) -> [u8; 8] {
        let mut psw = [0; 8];
        // The architecture permits storage of any size that contains the prefix area.
        let _ = self.storage().read(0, &mut psw);
        psw
    }

    /// Resets the machine, and starts a program again. The guest requested this. If it is not
    /// successful, the operator receives a message, and all CPUs are stopped.
    ///
    /// - `restart`: the place of the program.
    /// - `cpu`: the address of the CPU that starts.
    pub(crate) fn restart(&mut self, restart: Restart, cpu: u16) {
        let mut options = LoadOptions { cpu, ..LoadOptions::default() };
        let result = match restart {
            Restart::Storage => self
                .begin_load(options)
                .and_then(|()| self.finish_load(options, self.initial_psw())),
            Restart::Device { source: LoadDevice { set, number }, clear } => {
                self.tell(&format!(
                    "the program starts the system again from device {set}:{number:04X}"
                ));
                options.clear = clear;
                self.load(set, number, options)
            }
        };
        if let Err(error) = result {
            self.tell(&format!("the program cannot start the system again: {error}"));
        }
    }

    /// Does an initial program load and starts one CPU. A z/Architecture machine changes to
    /// ESA/390. If the function returns an error after the reset, all CPUs are stopped.
    ///
    /// - `set`: the subchannel set of the device.
    /// - `device`: the device number.
    /// - `options`: see [`LoadOptions`].
    pub fn load(&mut self, set: u8, device: u16, options: LoadOptions) -> Result<(), LoadError> {
        self.begin_load(options)?;
        let subchannel =
            self.system().channels.find_device(set, device).ok_or(LoadError::NoDevice(device))?;

        self.system().set_load_device(Some(LoadDevice { set, number: device }));

        // The architecture permits storage of any size that contains the prefix area.
        let _ = self.storage().store(0, FIRST_COMMAND);
        self.run_initial_program(options.cpu.into(), device, &subchannel)?;
        let psw = self.initial_psw();

        if self.architecture() != Architecture::S370 {
            let _ = self.storage().store(DEVICE, u64::from(subchannel.id().word()) << 32);
        } else if psw[1] & 8 != 0 {
            let _ = self.storage().store(DEVICE, u32::from(device));
        } else {
            // In BC mode, the PSW contains the device address.
            let _ = self.storage().store(2, device);
        }

        self.finish_load(options, psw)
    }

    /// Runs the channel program of the load, and waits until it ends.
    ///
    /// - `cpu`: the address of the CPU that receives the signal of the channel.
    /// - `device`: the device number.
    /// - `subchannel`: the subchannel of the device.
    fn run_initial_program(
        &self,
        cpu: usize,
        device: u16,
        subchannel: &Arc<Subchannel>,
    ) -> Result<(), LoadError> {
        let (mut path, _) = subchannel.store();
        path.flags |= PathFlags::ENABLED;
        path.options |= PathControl::CONCURRENT_SENSE;
        subchannel.modify(&path);
        let request = Request { flags: RequestFlags::PATHS, ..Request::default() };
        if subchannel.start(&request) != Outcome::Accepted {
            return Err(LoadError::NoDevice(device));
        }
        let result = self.wait_for_end(cpu, subchannel);
        path.options &= !PathControl::CONCURRENT_SENSE;
        subchannel.modify(&path);
        result
    }

    /// Waits until a channel program ends. The result is an error if the program was not
    /// successful.
    ///
    /// - `cpu`, `subchannel`: see [`Machine::run_initial_program`].
    fn wait_for_end(&self, cpu: usize, subchannel: &Subchannel) -> Result<(), LoadError> {
        let begin = Instant::now();
        let port = self.cpus()[cpu].port();
        // The device can send its last status after the channel completed its part.
        let mut unit = UnitStatus::default();
        while begin.elapsed() < LIMIT {
            port.acknowledge();
            let (Outcome::Accepted, Some(response)) = subchannel.test() else {
                port.wait(LIMIT.saturating_sub(begin.elapsed()));
                continue;
            };
            let StatusWord { flags, channel, .. } = response.status;
            unit |= response.status.unit;
            if unit == UnitStatus::COMPLETE && channel.is_empty() {
                return Ok(());
            }
            let is_first_part = unit == UnitStatus::CHANNEL_END && channel.is_empty();
            if !is_first_part && !flags.contains(StatusFlags::INTERMEDIATE) {
                let [a, b, c, d, ..] = response.extended_control;
                return Err(LoadError::Device { unit, channel, sense: [a, b, c, d] });
            }
        }
        self.system().channels.reset();
        Err(LoadError::Time)
    }
}
