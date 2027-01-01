// SPDX-License-Identifier: QPL-1.0
// GENERAL1.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) and others 2013-2023
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from general1.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Storage operands that have their address and length in a pair of registers.
//!
//! An instruction with such operands operates on one part of them after another,
//! and updates the registers after each part. Thus the registers are correct if
//! an exception occurs, or if the instruction stops before the end.

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Register;
use crate::operation::compare_logical;
use crate::program::Trap;
use crate::search::first_difference;
use crate::space::{Location, Space};

/// The number of bytes after which an instruction stops. The architecture calls
/// this the CPU-determined amount. The program continues the instruction, or the
/// CPU executes it again. Thus an interruption does not wait for a long operand.
pub const AMOUNT: u64 = 0x1000;

/// The maximum number of bytes in one part.
const PART: u64 = 256;

/// The size of the length in the register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthSize {
    /// The low 24 bits. The instruction does not change the other bits.
    Bits24,
    /// The full register in the 64-bit address mode, and otherwise the low half.
    AddressMode,
}

/// Reads the length of an operand from a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `size`: the part of the register that contains the length.
#[inline(always)]
pub fn length_register<A: Arch>(cpu: &Cpu<A>, register: Register, size: LengthSize) -> u64 {
    let length: u64 = cpu.register(register);
    match size {
        LengthSize::Bits24 => length & 0x00FF_FFFF,
        LengthSize::AddressMode if cpu.psw.mode().is_64_bit() => length,
        LengthSize::AddressMode => length & 0xFFFF_FFFF,
    }
}

/// A storage operand that has its address and length in a pair of registers.
#[derive(Clone, Copy, Debug)]
pub struct LongOperand {
    register: Register,
    size: LengthSize,
    /// The address of the first byte that the instruction did not process.
    pub address: u64,
    /// The number of bytes that the instruction did not process.
    pub length: u64,
}

impl LongOperand {
    /// Reads the operand from the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `register`: the register with the address. The length is in the next
    ///   register. An odd number causes a specification exception.
    /// - `size`: the size of the length.
    pub fn read<A: Arch>(cpu: &Cpu<A>, register: Register, size: LengthSize) -> Result<Self, Trap> {
        cpu.require_even(register)?;
        let length = length_register(cpu, register.next(), size);
        Ok(Self { register, size, address: cpu.address_register(register), length })
    }

    /// Moves the start of the operand, and writes the new address and length to
    /// the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `count`: the number of bytes that the instruction processed. It is not
    ///   more than the length.
    pub fn advance<A: Arch>(&mut self, cpu: &mut Cpu<A>, count: u64) {
        self.skip(cpu, count);
        self.write(cpu);
    }

    /// Moves the start of the operand, but does not change the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `count`: the number of bytes. It is not more than the length.
    pub fn skip<A: Arch>(&mut self, cpu: &Cpu<A>, count: u64) {
        self.address = cpu.wrap(self.address.wrapping_add(count));
        self.length -= count;
    }

    /// Writes the address and the length to the registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    pub fn write<A: Arch>(&self, cpu: &mut Cpu<A>) {
        cpu.set_address_register(self.register, self.address);
        let register = self.register.next();
        match self.size {
            LengthSize::Bits24 => {
                let high = cpu.register::<u32>(register) & 0xFF00_0000;
                cpu.set_register(register, high | self.length as u32);
            }
            LengthSize::AddressMode => cpu.set_address_register(register, self.length),
        }
    }

    /// Returns the place of the first byte that the instruction did not process.
    #[inline(always)]
    pub fn location(&self) -> Location {
        Space::from(self.register).at(self.address)
    }

    /// Returns the length of the next part.
    pub fn part(&self) -> u64 {
        self.length.min(PART)
    }
}

/// A buffer for one part of an operand.
type Buffer = [u8; PART as usize];

/// Returns the length of the next part of two operands. An operand with no more
/// bytes does not make the part shorter, because padding bytes follow it.
///
/// A part does not go across the end of a storage block. Thus the instruction completes
/// the bytes before the end also if the CPU is not permitted to access the next block.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `a`, `b`: the operands.
#[inline(always)]
fn common_part<A: Arch>(cpu: &Cpu<A>, a: &LongOperand, b: &LongOperand) -> u64 {
    let part = |operand: &LongOperand| operand.part().min(cpu.block_remainder(operand.address));
    match (part(a), part(b)) {
        (0, part) | (part, 0) => part,
        (a, b) => a.min(b),
    }
}

/// Reads the next part of an operand, or padding characters after its end.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `operand`: the operand.
/// - `pad`: the padding character.
/// - `into`: the bytes of the part.
fn fetch_or_pad<A: Arch, const SIZE: usize>(
    cpu: &mut Cpu<A>,
    operand: &LongOperand,
    pad: [u8; SIZE],
    into: &mut [u8],
) -> Result<(), Trap> {
    if operand.length == 0 {
        into.as_chunks_mut().0.fill(pad);
        return Ok(());
    }
    cpu.fetch_bytes(operand.location(), into)
}

/// Moves bytes, and then fills the remaining part of the target with the padding
/// character. It returns false if it stopped before the end.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `target`, `source`: the operands.
/// - `pad`: the padding character. The length of each operand is a multiple of its
///   size.
pub fn move_long<A: Arch, const SIZE: usize>(
    cpu: &mut Cpu<A>,
    target: &mut LongOperand,
    source: &mut LongOperand,
    pad: [u8; SIZE],
) -> Result<bool, Trap> {
    let mut buffer: Buffer = [0; PART as usize];
    let mut moved = 0;
    while target.length > 0 && moved < AMOUNT {
        let part = common_part(cpu, target, source);
        let bytes = &mut buffer[..part as usize];
        let result = fetch_or_pad(cpu, source, pad, bytes)
            .and_then(|()| cpu.store_bytes(target.location(), bytes));
        if let Err(trap) = result {
            if moved == 0 {
                return Err(trap);
            }
            // The stores can change the source. Thus the instruction must not start from
            // the beginning again. The exception occurs when it continues.
            break;
        }
        target.advance(cpu, part);
        source.advance(cpu, part.min(source.length));
        moved += part;
    }
    // If the target has no bytes, the instruction still writes the addresses.
    target.write(cpu);
    source.write(cpu);
    Ok(target.length == 0)
}

/// Compares bytes. The padding character follows the shorter operand. It returns the
/// condition code, or `None` if it stopped before it found a difference or the
/// end.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `first`, `second`: the operands. After a difference, they start at the bytes
///   that are different, or at the characters that contain them.
/// - `pad`: the padding character. The length of each operand is a multiple of its
///   size.
pub fn compare_long<A: Arch, const SIZE: usize>(
    cpu: &mut Cpu<A>,
    first: &mut LongOperand,
    second: &mut LongOperand,
    pad: [u8; SIZE],
) -> Result<Option<u8>, Trap> {
    let mut buffers: [Buffer; 2] = [[0; PART as usize]; 2];
    let mut compared = 0;
    loop {
        let part = common_part(cpu, first, second);
        if part == 0 {
            return Ok(Some(0));
        }
        if compared >= AMOUNT {
            return Ok(None);
        }
        let [a, b] = buffers.each_mut().map(|buffer| &mut buffer[..part as usize]);
        fetch_or_pad(cpu, first, pad, a)?;
        fetch_or_pad(cpu, second, pad, b)?;
        let difference = first_difference(a, b);
        // The operands stop at the start of a character.
        let equal = difference.map_or(part, |index| (index - index % SIZE) as u64);
        first.advance(cpu, equal.min(first.length));
        second.advance(cpu, equal.min(second.length));
        if let Some(index) = difference {
            return Ok(Some(compare_logical(a[index], b[index])));
        }
        compared += part;
    }
}
