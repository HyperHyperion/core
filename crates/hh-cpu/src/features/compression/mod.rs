// SPDX-License-Identifier: QPL-1.0
// CMPSC_2012.C (C) Copyright "Fish" (David B. Trout), 2012-2019
//              (c) Bernard van der Helm, 2000-2012
// CMPSCGET.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// CMPSCPUT.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// CMPSCMEM.C   (C) Copyright "Fish" (David B. Trout), 2012-2014
// Translated to Rust from cmpsc_2012.c, cmpscget.c, cmpscput.c and cmpscmem.c,
// Hyperion commit e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The compression facility: the `CMPSC` instruction.
//!
//! The instruction replaces strings of characters by symbols of 9 to 13 bits, or does
//! the opposite. The program supplies a dictionary that contains the strings.

mod compress;
mod dictionary;
mod expand;

use crate::access::{Access, Blocks};
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::long_operand::{LengthSize, LongOperand};
use crate::program::{ProgramCode, Trap};
use crate::space::{Location, Space};
use dictionary::SiblingFormat;

/// The name of [`Compression`].
const NAME: &str = "compression";
/// The facility that adds zero padding.
const ENHANCEMENT: u16 = 47;
/// The exception for a dictionary that is not correct.
const DATA_EXCEPTION: Trap = Trap { code: ProgramCode::DATA, data: 0 };
/// The number of uncompressed bytes after which the instruction stops with condition
/// code 3.
const AMOUNT: u64 = 0x10_0000;
/// The maximum number of characters in a symbol.
const LONGEST_SYMBOL: usize = 260;
/// Zero padding continues up to a multiple of this number.
const PADDING_BOUNDARY: u64 = 256;

/// The compression facility.
#[derive(Clone, Copy, Debug)]
pub struct Compression;

impl<A: Arch> Feature<A> for Compression {
    fn name(&self) -> &'static str {
        NAME
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xB263), "CMPSC", compression_call);
    }
}

/// The compression enhancement facility. It adds zero padding to `CMPSC`, which
/// examines the facility bit.
#[derive(Clone, Copy, Debug)]
pub struct CompressionEnhancement;

impl<A: Arch> Feature<A> for CompressionEnhancement {
    fn name(&self) -> &'static str {
        "compression-enhancement"
    }

    fn facilities(&self) -> &'static [u16] {
        &[ENHANCEMENT]
    }

    fn requires(&self) -> &'static [&'static str] {
        &[NAME]
    }

    fn install(&self, _set: &mut Installer<A>) {}
}

/// Bits of register 0.
struct Control;

impl Control {
    /// The instruction expands symbols. Otherwise, it compresses characters.
    const EXPAND: u32 = 0x100;
    /// The dictionary contains long sibling descriptors.
    const LONG_SIBLINGS: u32 = 0x200;
    /// The instruction changes each symbol with a table before it writes the symbol.
    const TRANSLATE: u32 = 0x1_0000;
    /// The instruction fills storage after the result with zeros.
    const PAD: u32 = 0x2_0000;
}

/// The number of bytes of the result after which the instruction writes them to storage.
const PART: usize = 256;
/// The space after a part: the longest symbol, and a write of eight bytes after it.
const SPACE: usize = LONGEST_SYMBOL + 8;

/// A part of the result that is not in main storage.
type Output = [u8; PART + SPACE];

/// The parts of the operands that the instruction did not process.
#[derive(Clone, Copy, Debug)]
struct Position {
    /// The space for the result.
    target: LongOperand,
    /// The data to process.
    source: LongOperand,
    /// The number of the first bit of the next symbol in its byte.
    bit: u32,
}

/// The operands of the instruction.
struct Call {
    position: Position,
    /// The address of the dictionary.
    dictionary: u64,
    /// The place of the table that changes each symbol.
    translation: Option<Location>,
    siblings: SiblingFormat,
    /// The number of bits in a symbol.
    symbol_bits: u32,
    source_blocks: Blocks<1>,
    /// The blocks of the two dictionaries. The largest dictionary has 16 blocks of 4K.
    dictionary_blocks: Blocks<32>,
}

impl Call {
    /// Reads the operands from the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the registers. Each is the first of a pair.
    /// - `control`: the value of register 0.
    fn read<A: Arch>(cpu: &Cpu<A>, op: Rre, control: u32) -> Result<Self, Trap> {
        let size = control >> 12 & 15;
        if !(1..=5).contains(&size) {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        let address = cpu.address_register(Register::new(1));
        let dictionary = address & !0xFFF;
        // The dictionary is in the address space of the second operand.
        let dictionary_space = Space::from(op.r2);
        let is_long = control & Control::LONG_SIBLINGS != 0;
        Ok(Self {
            position: Position {
                target: LongOperand::read(cpu, op.r1, LengthSize::AddressMode)?,
                source: LongOperand::read(cpu, op.r2, LengthSize::AddressMode)?,
                bit: (address & 7) as u32,
            },
            dictionary,
            translation: (control & Control::TRANSLATE != 0)
                .then(|| dictionary_space.at(dictionary + ((address & 0xFF8) << 4))),
            siblings: if is_long { SiblingFormat::Long } else { SiblingFormat::Short },
            symbol_bits: 8 + size,
            source_blocks: Blocks::new(Access::Fetch, Space::from(op.r2)),
            dictionary_blocks: Blocks::new(Access::Fetch, dictionary_space),
        })
    }

    /// Compresses or expands until an operand ends. It returns the condition code.
    ///
    /// If an exception occurs, the position tells which symbols are complete.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `expands`: true to expand, and false to compress.
    fn run<A: Arch>(&mut self, cpu: &mut Cpu<A>, expands: bool) -> Result<u8, Trap> {
        let first_length = self.position.source.length;
        let mut output = [0; _];
        loop {
            let start = self.position;
            let result = if expands {
                self.expand(cpu, &mut output)
            } else {
                self.compress(cpu, &mut output)
            };
            // Write the complete symbols also after an exception. The last byte of
            // compressed data can contain only a part of a symbol.
            let has_part = !expands && self.position.source.length < start.source.length;
            let length = (start.target.length - self.position.target.length) as usize
                + usize::from(has_part && self.position.bit != 0);
            if let Err(trap) = Self::write_output(cpu, start.target.location(), &output[..length]) {
                self.position = start;
                return Err(trap);
            }
            if let Some(condition) = result? {
                return Ok(condition);
            }
            if first_length - self.position.source.length >= AMOUNT {
                return Ok(3);
            }
        }
    }

    /// Writes a part of the result to main storage.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `at`: the place for the first byte.
    /// - `output`: the bytes.
    fn write_output<A: Arch>(
        cpu: &mut Cpu<A>,
        mut at: Location,
        output: &[u8],
    ) -> Result<(), Trap> {
        // One access to storage has 256 bytes or less.
        for part in output.chunks(256) {
            cpu.store_bytes(at, part)?;
            at = cpu.after(at, part.len() as u64);
        }
        Ok(())
    }

    /// Writes the position to the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn write_registers<A: Arch>(&self, cpu: &mut Cpu<A>) {
        self.position.target.write(cpu);
        self.position.source.write(cpu);
        let register = Register::new(1);
        let address = cpu.address_register(register) & !7 | u64::from(self.position.bit);
        cpu.set_address_register(register, address);
    }

    /// Returns the number of bytes that contain a part of the next symbol.
    fn symbol_bytes(&self) -> u64 {
        (self.position.bit + self.symbol_bits).div_ceil(8).into()
    }

    /// Moves to the next symbol. It returns the number of bytes before that symbol
    /// which the instruction does not need again.
    fn next_symbol(&mut self) -> u64 {
        let end = self.position.bit + self.symbol_bits;
        self.position.bit = end % 8;
        (end / 8).into()
    }

    /// Reads up to eight bytes of the source. The first is in the high byte of the
    /// result. The bytes after the length contain any value.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `offset`: the offset of the first byte.
    /// - `length`: the number of bytes that the caller needs.
    #[inline(always)]
    fn read_source<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        offset: usize,
        length: usize,
    ) -> Result<u64, Trap> {
        let at = cpu.after(self.position.source.location(), offset as u64);
        if cpu.block_remainder(at.address) >= 8 {
            let absolute = self.source_blocks.absolute(cpu, at.address)?;
            return Ok(cpu.storage().load(absolute)?);
        }
        let mut buffer = [0; 8];
        cpu.fetch_bytes(at, &mut buffer[..length])?;
        Ok(u64::from_be_bytes(buffer))
    }

    /// Reads an entry of the dictionary. A symbol with too many bits causes a data
    /// exception.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `dictionary`: the address of the dictionary.
    /// - `symbol`: the number of the entry.
    #[inline(always)]
    fn entry<A: Arch>(
        &mut self,
        cpu: &mut Cpu<A>,
        dictionary: u64,
        symbol: usize,
    ) -> Result<u64, Trap> {
        if symbol >> self.symbol_bits != 0 {
            return Err(DATA_EXCEPTION);
        }
        let address = cpu.wrap(dictionary + 8 * symbol as u64);
        let absolute = self.dictionary_blocks.absolute(cpu, address)?;
        Ok(cpu.storage().load(absolute)?)
    }

    /// Writes zeros after the result, up to the next boundary. If the operand ends
    /// before the boundary, it writes nothing.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `has_part`: true if the next byte can contain a part of the last symbol.
    fn pad<A: Arch>(&self, cpu: &mut Cpu<A>, has_part: bool) -> Result<(), Trap> {
        let mut rest = self.position.target;
        if has_part && self.position.bit != 0 && rest.length > 0 {
            rest.skip(cpu, 1);
        }
        let count = rest.address.wrapping_neg() % PADDING_BOUNDARY;
        if count == 0 || count > rest.length {
            return Ok(());
        }
        cpu.store_bytes(rest.location(), &[0; PADDING_BOUNDARY as usize][..count as usize])
    }
}

/// `CMPSC`: compresses characters into symbols, or expands symbols into characters.
///
/// - Register 0 contains the options of [`Control`] and the symbol size.
/// - Register 1 contains the address of the dictionary, and the number of the first bit
///   of the first symbol.
///
/// Condition code 0 tells that the source is empty, 1 that the target is full, and 3
/// that the program must continue the instruction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the registers of the target and the source.
fn compression_call<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let control: u32 = cpu.register(Register::new(0));
    let mut call = Call::read(cpu, op, control)?;
    let expands = control & Control::EXPAND != 0;
    let result = call.run(cpu, expands);
    call.write_registers(cpu);
    cpu.psw.condition = result?;
    if control & Control::PAD != 0 && cpu.instructions().has_facility(ENHANCEMENT) {
        call.pad(cpu, !expands)?;
    }
    Ok(())
}
