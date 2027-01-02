// SPDX-License-Identifier: QPL-1.0
// FBADASD.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// DASDTAB.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) and others 2013-2023
// Translated to Rust from fbadasd.c and dasdtab.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The control unit of the disks that have blocks of the same length.

use std::path::Path;

use hh_channel::{Command, ControlUnit, DeviceLine, Sense, Transfer, UnitStatus, code};
use hh_devices::disk::block::{BLOCK_LENGTH, BlockDisk, BlockImage, BlockModel, Part};
use hh_devices::disk::shared::{DiskDescription, RemoteDisk};
use hh_devices::disk::{Access, DiskError};

use crate::arguments::{Argument, host_error};
use crate::device::{description, identifier, type_number};
use crate::disk_image::{DiskPanel, HostError, ImageOptions};
use crate::{ConfigurationError, Device, DeviceType, Environment, Location};

/// The types of disks.
pub(crate) struct BlockDiskType;

impl DeviceType for BlockDiskType {
    fn names(&self) -> &'static [&'static str] {
        &["0671", "3310", "3370", "9313", "9332", "9335", "9336"]
    }

    fn create(
        &self,
        name: &'static str,
        arguments: &[String],
        _line: &DeviceLine,
        environment: &Environment<'_>,
    ) -> Result<Device, ConfigurationError> {
        let file = arguments.first().ok_or(ConfigurationError::Missing("the disk image"))?;
        let options = Options::read(arguments, ImageOptions::new(file, environment))?;
        let mut image = options.open(file)?;
        let (number, blocks) = (type_number(name), image.blocks);
        let model = BlockModel::with_blocks(number, blocks).expect("each name has a model");
        let identifier = identifier((model.control_unit, 1), (model.device_type, model.model));
        let characteristics = characteristics(model, blocks);
        let properties = DiskDescription {
            identifier: identifier.to_vec(),
            characteristics: characteristics.to_vec(),
            serial: image.store.serial(),
            control_unit: (model.control_unit, 1),
            access: image.access,
            blocks: Some((blocks, image.group_blocks)),
        };
        let Location { set, number, .. } = environment.location;
        image.store = environment.disks.share(set, number, image.store, properties);
        let disk = BlockDisk::new(image);
        let text = description(
            file,
            &[
                ("ro", disk.access() != Access::ReadWrite),
                ("fw", disk.access() == Access::PretendsToWrite),
                (&format!("[start {}]", options.part.start), options.part.start != 0),
                (&format!("[{} blocks]", disk.blocks()), true),
                (&format!("[{} files]", disk.file_count()), disk.file_count() > 1),
            ],
        );
        let error = HostError::default();
        let unit = BlockDiskUnit {
            identifier,
            characteristics,
            disk,
            sense: Sense::new(SENSE_LENGTH),
            chain: Chain::default(),
            error: error.clone(),
            has_lost_data: false,
        };
        Ok(Device { unit: Box::new(unit), panel: Box::new(DiskPanel::new(text, error)) })
    }
}

/// The options of a disk in the configuration.
#[derive(Default)]
struct Options {
    image: ImageOptions,
    part: Part,
}

impl Options {
    /// Reads the options. The arguments after the file can have two numbers: the first block, and
    /// the number of blocks.
    ///
    /// - `arguments`: the arguments. The first one is not an option.
    /// - `image`: the usual options of the disk image.
    fn read(arguments: &[String], image: ImageOptions) -> Result<Self, ConfigurationError> {
        let mut options = Self { image, part: Part::default() };
        let mut numbers = 0;
        for argument in Argument::all(arguments, 1) {
            // The type of the control unit has no effect, as in Hyperion.
            if options.image.accept(argument)? || argument.value("cu").is_some() {
                continue;
            }
            numbers += 1;
            match (numbers, argument.text) {
                (1, number) => options.part.start = argument.number(number, |_| true)?,
                (2, "*") => {}
                (2, number) => {
                    options.part.blocks = Some(argument.number(number, |blocks| blocks != 0)?);
                }
                _ => return Err(argument.unknown()),
            }
        }
        Ok(options)
    }

    /// Opens the disk.
    ///
    /// - `file`: the name of the file. It has no effect for a disk of a different emulator.
    fn open(&self, file: &str) -> Result<BlockImage, ConfigurationError> {
        let Self { image, part } = self;
        let Some(address) = &image.remote else {
            return BlockImage::open(
                Path::new(file),
                image.shadows.as_deref(),
                image.access,
                *part,
            )
            .map_err(host_error(file));
        };
        if *part != Part::default() {
            return Err(ConfigurationError::Conflict(
                "a disk of a different emulator",
                "a part of the file",
            ));
        }
        let store = image.connect(address, true)?;
        let RemoteDisk::Blocks(blocks) = store.properties() else {
            unreachable!("the connection examines the kind of the disk")
        };
        Ok(BlockImage::remote(store, blocks, image.access))
    }
}

/// The number of sense bytes.
const SENSE_LENGTH: usize = 24;
/// The number of bytes in the log of the control unit.
const LOG_LENGTH: usize = 24;
/// The number of bytes in the device characteristics.
const CHARACTERISTICS_LENGTH: usize = 32;

/// The command codes.
mod command {
    pub(super) const READ_INITIAL_PROGRAM: u8 = 0x02;
    pub(super) const UNCONDITIONAL_RESERVE: u8 = 0x14;
    pub(super) const WRITE: u8 = 0x41;
    pub(super) const READ: u8 = 0x42;
    pub(super) const LOCATE: u8 = 0x43;
    pub(super) const DEFINE_EXTENT: u8 = 0x63;
    pub(super) const READ_CHARACTERISTICS: u8 = 0x64;
    pub(super) const RELEASE: u8 = 0x94;
    pub(super) const READ_LOG: u8 = 0xA4;
    pub(super) const RESERVE: u8 = 0xB4;
}

/// The values of the first byte of a locate command.
mod operation {
    /// The bits that select the operation.
    pub(super) const MASK: u8 = 0x0F;
    /// The bits that must be zero.
    pub(super) const RESERVED: u8 = 0xE0;
    pub(super) const WRITE: u8 = 0x01;
    /// Reads data that the disk has more than one time.
    pub(super) const READ_REPLICATED: u8 = 0x02;
    pub(super) const FORMAT_DEFECTIVE: u8 = 0x04;
    pub(super) const WRITE_AND_VERIFY: u8 = 0x05;
    pub(super) const READ: u8 = 0x06;
}

/// The values of the first byte of a define extent command.
mod mask {
    /// The bits that control the write operations.
    pub(super) const WRITE_CONTROL: u8 = 0xC0;
    /// The program cannot format blocks.
    pub(super) const NO_FORMAT: u8 = 0x00;
    /// The program cannot write.
    pub(super) const NO_WRITE: u8 = 0x40;
    /// The bit that must be zero.
    pub(super) const RESERVED: u8 = 0x20;
}

/// The reason why the control unit ended a command: the first two sense bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fault([u8; 2]);

impl Fault {
    /// The command, its data or its position in the channel program is not correct.
    const REJECTED: Self = Self([Sense::COMMAND_REJECT, 0]);
    /// The host or the disk image has an error.
    const EQUIPMENT: Self = Self([Sense::EQUIPMENT_CHECK, 0]);
    /// The disk is read-only.
    const READ_ONLY: Self = Self([Sense::EQUIPMENT_CHECK, 0x02]);
}

/// The blocks that the program can use, from the last define extent command.
#[derive(Clone, Copy)]
struct Extent {
    mask: u8,
    /// The position of the extent on the disk.
    start: u32,
    /// The number of the first block in the data set of the program.
    first: u32,
    /// The number of the last block in the data set of the program.
    last: u32,
}

/// The blocks that the next command reads or writes, from the last locate command.
#[derive(Clone, Copy, Default)]
struct Located {
    operation: u8,
    /// The first block on the disk.
    block: u32,
    count: u32,
}

/// The information that stays from one command of a channel program to the next one.
#[derive(Default)]
struct Chain {
    extent: Option<Extent>,
    located: Located,
}

/// Makes the answer to the command `READ DEVICE CHARACTERISTICS`.
///
/// - `model`: the model.
/// - `blocks`: the number of blocks.
fn characteristics(model: &BlockModel, blocks: u32) -> [u8; CHARACTERISTICS_LENGTH] {
    /// The operation modes, the features and the class of the device.
    const MODES_AND_CLASS: [u8; 3] = [0x30, 0x08, 0x21];
    let mut bytes = [0; CHARACTERISTICS_LENGTH];
    bytes[..3].copy_from_slice(&MODES_AND_CLASS);
    bytes[3] = model.code;
    bytes[4..6].copy_from_slice(&(BLOCK_LENGTH as u16).to_be_bytes());
    bytes[6..10].copy_from_slice(&model.turn_blocks.to_be_bytes());
    bytes[10..14].copy_from_slice(&model.position_blocks.to_be_bytes());
    bytes[14..18].copy_from_slice(&blocks.to_be_bytes());
    bytes
}

/// Reads the data of a control command. Too few data are an error.
///
/// - `data`: the data of the command.
fn parameters<const N: usize>(data: &mut Transfer<'_>) -> Result<[u8; N], Fault> {
    let mut bytes = [0; N];
    if data.take(&mut bytes) < N { Err(Fault::REJECTED) } else { Ok(bytes) }
}

/// Reads a number from the data of a command.
///
/// - `bytes`: the data.
/// - `start`: the position of the number.
fn word(bytes: &[u8], start: usize) -> u32 {
    u32::from_be_bytes(*bytes[start..].first_chunk().expect("the data have the number"))
}

/// The control unit of a disk.
struct BlockDiskUnit {
    disk: BlockDisk,
    identifier: [u8; 7],
    characteristics: [u8; CHARACTERISTICS_LENGTH],
    sense: Sense,
    chain: Chain,
    error: HostError,
    /// The host could not write the last changes of a channel program, or could not get the disk from
    /// a different emulator. The program gets this error with its next command.
    has_lost_data: bool,
}

impl BlockDiskUnit {
    /// Executes a command, and returns the status or the error.
    ///
    /// - `command`: the command.
    /// - `data`: the data of the command.
    fn run(&mut self, command: &Command, data: &mut Transfer<'_>) -> Result<UnitStatus, Fault> {
        if command.previous.is_none() {
            self.chain = Chain::default();
        }
        if command.code != code::SENSE && std::mem::take(&mut self.has_lost_data) {
            return Err(Fault::EQUIPMENT);
        }
        match command.code {
            code::NO_OPERATION => {}
            code::SENSE => return Ok(self.read_sense(data)),
            code::SENSE_IDENTIFIER => _ = data.put(&self.identifier),
            command::READ_INITIAL_PROGRAM => self.read_initial_program(command, data)?,
            command::READ => self.read(command, data)?,
            command::WRITE => self.write(command, data)?,
            command::LOCATE => self.locate(data)?,
            command::DEFINE_EXTENT => self.define_extent(data)?,
            command::READ_CHARACTERISTICS => _ = data.put(&self.characteristics),
            command::READ_LOG => _ = data.put(&[0; LOG_LENGTH]),
            command::RESERVE if self.chain.extent.is_none() => return self.reserve(data),
            command::UNCONDITIONAL_RESERVE if command.previous.is_none() => {
                return self.reserve(data);
            }
            command::RELEASE if self.chain.extent.is_none() => {
                self.disk.disk().release().map_err(|error| report(&self.error, error))?;
                return Ok(self.read_sense(data));
            }
            _ => return Err(Fault::REJECTED),
        }
        Ok(UnitStatus::COMPLETE)
    }

    /// Reserves the disk for this system, and sends the sense data.
    ///
    /// - `data`: receives the sense data.
    fn reserve(&mut self, data: &mut Transfer<'_>) -> Result<UnitStatus, Fault> {
        self.disk.disk().reserve().map_err(|error| report(&self.error, error))?;
        Ok(self.read_sense(data))
    }

    /// Keeps an error that did not occur during a command. The next command reports it.
    ///
    /// - `result`: the result of the function.
    fn keep(&mut self, result: Result<(), DiskError>) {
        if let Err(error) = result {
            report(&self.error, error);
            self.has_lost_data = true;
        }
    }

    /// Reads the first block of the disk. After this, the program can use the full disk.
    ///
    /// - `command`: the command.
    /// - `data`: receives the block.
    fn read_initial_program(
        &mut self,
        command: &Command,
        data: &mut Transfer<'_>,
    ) -> Result<(), Fault> {
        if command.previous.is_some_and(|code| code != command::READ_INITIAL_PROGRAM) {
            return Err(Fault::REJECTED);
        }
        let last = self.disk.blocks() - 1;
        self.chain.extent = Some(Extent { mask: 0, start: 0, first: 0, last });
        data.put(self.disk.read(0, 1).map_err(|error| report(&self.error, error))?);
        Ok(())
    }

    /// Selects the blocks that the program can use.
    ///
    /// - `data`: the data of the command.
    fn define_extent(&mut self, data: &mut Transfer<'_>) -> Result<(), Fault> {
        let bytes: [u8; 16] = parameters(data)?;
        let (start, first, last) = (word(&bytes, 4), word(&bytes, 8), word(&bytes, 12));
        let blocks = self.disk.blocks();
        let is_on_disk = first <= last && start < blocks && last - first < blocks - start;
        // VM/ESA puts a value into the reserved bytes 1 to 3. Thus do not examine them.
        if self.chain.extent.is_some() || bytes[0] & mask::RESERVED != 0 || !is_on_disk {
            return Err(Fault::REJECTED);
        }
        self.chain.extent = Some(Extent { mask: bytes[0], start, first, last });
        Ok(())
    }

    /// Selects the blocks for the next command.
    ///
    /// - `data`: the data of the command.
    fn locate(&mut self, data: &mut Transfer<'_>) -> Result<(), Fault> {
        let bytes: [u8; 8] = parameters(data)?;
        let extent = self.chain.extent.ok_or(Fault::REJECTED)?;
        let [code, copies, c0, c1, ..] = bytes;
        let operation = code & operation::MASK;
        let write_control = extent.mask & mask::WRITE_CONTROL;
        let is_permitted = match operation {
            operation::WRITE | operation::WRITE_AND_VERIFY => write_control != mask::NO_WRITE,
            operation::FORMAT_DEFECTIVE => write_control != mask::NO_FORMAT,
            operation::READ | operation::READ_REPLICATED => true,
            _ => false,
        };
        let count = u16::from_be_bytes([c0, c1]);
        let first = word(&bytes, 4);
        let end = u64::from(first) + u64::from(count);
        let is_in_extent = count != 0 && first >= extent.first && end <= u64::from(extent.last) + 1;
        let has_copies = operation != operation::READ_REPLICATED
            || (copies != 0 && is_in_extent && u16::from(copies).is_multiple_of(count));
        if code & operation::RESERVED != 0 || !is_permitted || !is_in_extent || !has_copies {
            return Err(Fault::REJECTED);
        }
        let block = extent.start + (first - extent.first);
        self.chain.located = Located { operation, block, count: count.into() };
        Ok(())
    }

    /// Reads the blocks that the locate command selected.
    ///
    /// - `command`: the command.
    /// - `data`: receives the blocks.
    fn read(&mut self, command: &Command, data: &mut Transfer<'_>) -> Result<(), Fault> {
        let Located { operation, mut block, mut count } = self.chain.located;
        let is_located = command.previous == Some(command::LOCATE)
            && matches!(operation, operation::READ | operation::READ_REPLICATED);
        // After the initial program, no blocks are selected. Thus the command reads nothing.
        if !is_located && command.previous != Some(command::READ_INITIAL_PROGRAM) {
            return Err(Fault::REJECTED);
        }
        while count > 0 {
            let part = self.disk.read(block, count).map_err(|error| report(&self.error, error))?;
            if !data.put(part) {
                break;
            }
            let blocks = (part.len() / BLOCK_LENGTH) as u32;
            block += blocks;
            count -= blocks;
        }
        Ok(())
    }

    /// Writes the blocks that the locate command selected. If the program does not have sufficient
    /// data, the remaining bytes of the blocks become zeros.
    ///
    /// - `command`: the command.
    /// - `data`: the data for the blocks.
    fn write(&mut self, command: &Command, data: &mut Transfer<'_>) -> Result<(), Fault> {
        let Located { operation, mut block, mut count } = self.chain.located;
        if command.previous != Some(command::LOCATE)
            || !matches!(operation, operation::WRITE | operation::WRITE_AND_VERIFY)
        {
            return Err(Fault::REJECTED);
        }
        while count > 0 {
            let part =
                self.disk.change(block, count).map_err(|error| report(&self.error, error))?;
            let length = data.take(part);
            if length < part.len() {
                part[length..].fill(0);
                data.report_missing_data();
            }
            let blocks = (part.len() / BLOCK_LENGTH) as u32;
            block += blocks;
            count -= blocks;
        }
        Ok(())
    }
}

/// Keeps the text of a host error for the operator, and returns the error for the program.
///
/// - `place`: keeps the text.
/// - `error`: the error.
fn report(place: &HostError, error: DiskError) -> Fault {
    match error {
        DiskError::NoTrack => Fault::REJECTED,
        DiskError::ReadOnly => Fault::READ_ONLY,
        DiskError::InvalidTrack => Fault::EQUIPMENT,
        DiskError::Host(error) => {
            place.keep(&error);
            Fault::EQUIPMENT
        }
    }
}

impl ControlUnit for BlockDiskUnit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn identifier(&self) -> &[u8] {
        &self.identifier
    }

    fn begin(&mut self) {
        let result = self.disk.disk().begin().map(drop);
        self.keep(result);
    }

    fn end(&mut self) {
        let result = self.disk.disk().end();
        self.keep(result);
    }

    fn reset(&mut self) {
        self.sense.clear();
        let result = self.disk.disk().release();
        self.keep(result);
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.run(command, data).unwrap_or_else(|Fault([first, second])| {
            let status = self.sense.fail(first);
            self.sense.bytes_mut()[1] = second;
            status
        })
    }

    /// Executes a command. Each command can be the first one of a channel program. Thus this
    /// control unit does not have a different function for the usual commands.
    fn perform(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        self.execute(command, data)
    }
}
