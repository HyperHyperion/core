// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instruction that makes random numbers.

use hh_crypto::{GENERATOR_BLOCK, GENERATOR_STATE, Generator, fill_random};

use super::{Function, PARAMETERS, PRNO, require_pairs};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rre};
use crate::long_operand::{AMOUNT, LengthSize, LongOperand};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// The function code of the generator of pseudorandom numbers.
const PSEUDORANDOM: u8 = 3;
/// The function code that tells how many raw random bits the CPU uses.
const RATIO: u8 = 112;
/// The result of [`RATIO`]: the number of raw bytes, and the number of good random bytes that
/// the CPU makes from them.
const RATIO_RESULT: [u32; 2] = [192, 32];
/// The maximum number of bytes in a seed.
const LONGEST_SEED: usize = 512;

/// `PRNO`: makes random numbers.
///
/// The architecture permits condition code 3 after a part of the numbers. This CPU executes the
/// instruction again instead, because Hyperion always completes it. Some programs do not
/// examine the condition code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` and `r2` are the first registers of pairs, which contain the
///   addresses and lengths of two storage operands.
pub(super) fn perform_random_number_operation<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r1, op.r2])?;
    let Some(function) = Function::select(cpu, PRNO)? else { return Ok(()) };
    match function {
        Function { code: PSEUDORANDOM, modifier: true } => seed(cpu, op.r2),
        Function { code: PSEUDORANDOM, modifier: false } => generate(cpu, op.r1),
        Function { code: RATIO, .. } => {
            let [raw, good] = RATIO_RESULT.map(u64::from);
            cpu.store(cpu.register_operand(PARAMETERS), raw << 32 | good)?;
            cpu.psw.condition = 0;
            Ok(())
        }
        _ => store_random(cpu, op),
    }
}

/// The generator in the parameter block.
struct State {
    at: Location,
    /// The number of requests since the seed, and the next request. Zero tells that the
    /// generator has no seed.
    requests: u32,
    /// The number of bytes that the generator made.
    bytes: u64,
    generator: Generator,
}

impl State {
    /// The number of bytes in the parameter block.
    const LENGTH: usize = 240;

    /// Reads the parameter block. It also examines store access.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn read<A: Arch>(cpu: &mut Cpu<A>) -> Result<Self, Trap> {
        let at = cpu.register_operand(PARAMETERS);
        cpu.span(at, Self::LENGTH as u64, Access::Store)?;
        let mut block = [0; Self::LENGTH];
        cpu.fetch_bytes(at, &mut block)?;
        let value = |start: usize| {
            let bytes: &[u8; GENERATOR_STATE] = block[start..].first_chunk().expect("it fits");
            *bytes
        };
        Ok(Self {
            at,
            requests: u32::from_be_bytes(block[4..8].try_into().expect("it has 4 bytes")),
            bytes: u64::from_be_bytes(block[8..16].try_into().expect("it has 8 bytes")),
            generator: Generator { value: value(17), constant: value(129) },
        })
    }

    /// Writes the parameter block. The bytes that have no function become zero.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn store<A: Arch>(&self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        let mut block = [0; Self::LENGTH];
        block[4..8].copy_from_slice(&self.requests.to_be_bytes());
        block[8..16].copy_from_slice(&self.bytes.to_be_bytes());
        block[17..128].copy_from_slice(&self.generator.value);
        block[129..].copy_from_slice(&self.generator.constant);
        cpu.store_bytes(self.at, &block)
    }
}

/// Gives a seed to the generator.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the first register of the pair with the address and the length of the seed.
fn seed<A: Arch>(cpu: &mut Cpu<A>, register: Register) -> Result<(), Trap> {
    let mut operand = LongOperand::read(cpu, register, LengthSize::AddressMode)?;
    if operand.length > LONGEST_SEED as u64 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let mut state = State::read(cpu)?;
    let mut seed = [0; LONGEST_SEED];
    let seed = &mut seed[..operand.length as usize];
    for part in seed.chunks_mut(256) {
        cpu.fetch_bytes(operand.location(), part)?;
        operand.skip(cpu, part.len() as u64);
    }
    if state.requests == 0 {
        state.bytes = 0;
        state.generator = Generator::new(seed);
    } else {
        state.generator.reseed(seed);
    }
    state.requests = 1;
    state.store(cpu)?;
    cpu.psw.condition = 0;
    Ok(())
}

/// Stores pseudorandom numbers. The instruction goes from right to left. Thus the remaining
/// length gives the number of the next block.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the first register of the pair with the address and the length of the
///   result. The instruction does not change the address.
fn generate<A: Arch>(cpu: &mut Cpu<A>, register: Register) -> Result<(), Trap> {
    const BLOCK: u64 = GENERATOR_BLOCK as u64;
    let target = LongOperand::read(cpu, register, LengthSize::AddressMode)?;
    let mut state = State::read(cpu)?;
    if state.requests == 0 {
        return Err(ProgramCode::DATA.into());
    }
    let mut length = target.length;
    while length > 0 && target.length - length < AMOUNT {
        let number = (length - 1) / BLOCK;
        let start = number * BLOCK;
        let numbers = state.generator.block(number);
        let at = cpu.after(target.location(), start);
        cpu.store_bytes(at, &numbers[..(length - start) as usize])?;
        state.bytes = state.bytes.wrapping_add(length - start);
        state.store(cpu)?;
        length = start;
        cpu.set_address_register(register.next(), length);
    }
    if length > 0 {
        cpu.repeat_instruction();
        return Ok(());
    }
    state.generator.advance(state.requests);
    state.requests = state.requests.wrapping_add(1);
    state.store(cpu)?;
    cpu.psw.condition = 0;
    Ok(())
}

/// Stores random numbers of the host in the two operands.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the first registers of the pairs with the addresses and the lengths.
fn store_random<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    let mut processed = 0;
    for register in [op.r1, op.r2] {
        let mut target = LongOperand::read(cpu, register, LengthSize::AddressMode)?;
        while target.length > 0 {
            if processed >= AMOUNT {
                cpu.repeat_instruction();
                return Ok(());
            }
            let part = target.part();
            let mut numbers = [0; 256];
            let numbers = &mut numbers[..part as usize];
            fill_random(numbers);
            cpu.store_bytes(target.location(), numbers)?;
            target.advance(cpu, part);
            processed += part;
        }
    }
    cpu.psw.condition = 0;
    Ok(())
}
