// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The instructions that process a message: the ciphers, the authentication codes and the
//! message digests.
//!
//! [`process`] contains the sequence that all these instructions have in common. A
//! [`Transform`] contains the difference between them.

use hh_crypto::{Cipher, Digest, LONGEST_DIGEST_BLOCK, LONGEST_STATE, Mode, ghash};

use super::keys::Key;
use super::{Function, KIMD, KLMD, KM, KMAC, KMC, KMCTR, KMF, KMO, PARAMETERS, require_pairs};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::{Register, Rre, RrfA};
use crate::instruction_set::Opcode;
use crate::long_operand::{LengthSize, LongOperand};
use crate::program::{ProgramCode, Trap};
use crate::space::Location;

/// The number of bytes after which an instruction stops with condition code 3.
const AMOUNT: u64 = 0x4000;
/// The maximum number of bytes that an instruction processes before it changes the registers.
const PART: usize = 256;

/// The operation on a part of the message.
trait Transform<A: Arch> {
    /// Processes a part of the message. It does not change storage or registers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `data`: the part. The result replaces it.
    fn apply(&mut self, cpu: &mut Cpu<A>, data: &mut [u8]) -> Result<(), Trap>;

    /// Changes the parameter block and the additional registers, after the CPU stores the
    /// result of the part.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn commit(&mut self, cpu: &mut Cpu<A>) -> Result<(), Trap>;
}

/// The chaining value in the parameter block.
struct Chain {
    at: Location,
    length: usize,
    value: [u8; LONGEST_STATE],
}

impl Chain {
    /// Reads the chaining value. It also examines store access. Thus no exception can occur
    /// between the store of a result and the store of its chaining value.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `at`: the place of the chaining value.
    /// - `length`: the number of bytes.
    fn read<A: Arch>(cpu: &mut Cpu<A>, at: Location, length: usize) -> Result<Self, Trap> {
        cpu.span(at, length as u64, Access::Store)?;
        let mut value = [0; _];
        cpu.fetch_bytes(at, &mut value[..length])?;
        Ok(Self { at, length, value })
    }

    /// Returns the bytes of the chaining value.
    fn bytes(&mut self) -> &mut [u8] {
        &mut self.value[..self.length]
    }

    /// Writes the chaining value to the parameter block.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn store<A: Arch>(&self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        cpu.store_bytes(self.at, &self.value[..self.length])
    }
}

/// A block cipher in one of its modes.
struct ModeTransform {
    mode: Mode,
    cipher: Cipher,
    chain: Option<Chain>,
}

impl<A: Arch> Transform<A> for ModeTransform {
    fn apply(&mut self, _cpu: &mut Cpu<A>, data: &mut [u8]) -> Result<(), Trap> {
        let chain = self.chain.as_mut().map_or(&mut [][..], Chain::bytes);
        self.mode.apply(&self.cipher, chain, data);
        Ok(())
    }

    fn commit(&mut self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        self.chain.as_ref().map_or(Ok(()), |chain| chain.store(cpu))
    }
}

/// A block cipher that makes a key stream from the counters of the program.
struct CounterTransform {
    cipher: Cipher,
    register: Register,
    /// The place of the next counter.
    counters: Location,
}

impl<A: Arch> Transform<A> for CounterTransform {
    fn apply(&mut self, cpu: &mut Cpu<A>, data: &mut [u8]) -> Result<(), Trap> {
        let mut stream = [0; PART];
        let stream = &mut stream[..data.len()];
        cpu.fetch_bytes(self.counters, stream)?;
        self.cipher.encrypt(stream);
        data.iter_mut().zip(stream).for_each(|(byte, stream)| *byte ^= *stream);
        self.counters = cpu.after(self.counters, data.len() as u64);
        Ok(())
    }

    fn commit(&mut self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        cpu.set_address_register(self.register, self.counters.address);
        Ok(())
    }
}

/// A message digest.
struct DigestTransform {
    digest: Digest,
    chain: Chain,
}

impl<A: Arch> Transform<A> for DigestTransform {
    fn apply(&mut self, _cpu: &mut Cpu<A>, data: &mut [u8]) -> Result<(), Trap> {
        self.digest.process(self.chain.bytes(), data);
        Ok(())
    }

    fn commit(&mut self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        self.chain.store(cpu)
    }
}

/// The authentication code of the Galois counter mode.
struct GaloisTransform {
    key: [u8; 16],
    at: Location,
    chain: [u8; 16],
}

impl<A: Arch> Transform<A> for GaloisTransform {
    fn apply(&mut self, _cpu: &mut Cpu<A>, data: &mut [u8]) -> Result<(), Trap> {
        ghash(&mut self.chain, &self.key, data);
        Ok(())
    }

    fn commit(&mut self, cpu: &mut Cpu<A>) -> Result<(), Trap> {
        cpu.store_array(self.at, &self.chain)
    }
}

/// Reads the operand with the message. The result is `None` if the message has no bytes. The
/// instruction is then complete, with condition code 0.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the first register of the pair with the address and the length.
/// - `unit`: the length must be a multiple of this.
fn message<A: Arch>(
    cpu: &mut Cpu<A>,
    register: Register,
    unit: usize,
) -> Result<Option<LongOperand>, Trap> {
    let message = LongOperand::read(cpu, register, LengthSize::AddressMode)?;
    if !message.length.is_multiple_of(unit as u64) {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if message.length == 0 {
        cpu.psw.condition = 0;
        return Ok(None);
    }
    Ok(Some(message))
}

/// Processes the full units of a message, and sets the condition code. After each part, the
/// registers and the parameter block describe the remaining message. Thus the instruction
/// can start again after an exception.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `target`: the register with the address of the result, if the instruction stores one.
/// - `message`: the message, with one unit or more.
/// - `unit`: the number of bytes that the instruction processes as one.
/// - `transform`: the operation.
fn process<A: Arch>(
    cpu: &mut Cpu<A>,
    target: Option<Register>,
    message: &mut LongOperand,
    unit: usize,
    mut transform: impl Transform<A>,
) -> Result<(), Trap> {
    let longest = (PART - PART % unit) as u64;
    let mut buffer = [0; PART];
    let mut processed = 0;
    while message.length >= unit as u64 && processed < AMOUNT {
        let length = longest.min(message.length - message.length % unit as u64);
        let data = &mut buffer[..length as usize];
        cpu.fetch_bytes(message.location(), data)?;
        transform.apply(cpu, data)?;
        if let Some(target) = target {
            let at = cpu.register_operand(target);
            cpu.store_bytes(at, data)?;
            cpu.set_address_register(target, cpu.after(at, length).address);
        }
        transform.commit(cpu)?;
        message.advance(cpu, length);
        processed += length;
    }
    cpu.psw.condition = if message.length >= unit as u64 { 3 } else { 0 };
    Ok(())
}

/// Processes a message with a block cipher. The parameter block contains the chaining value,
/// if the mode has one, and the key.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `target`: the register with the address of the result, if the instruction stores one.
/// - `source`: the first register of the pair with the address and length of the message.
/// - `mode`: the mode of operation.
/// - `function`: the function.
fn process_with_cipher<A: Arch>(
    cpu: &mut Cpu<A>,
    target: Option<Register>,
    source: Register,
    mode: Mode,
    function: Function,
) -> Result<(), Trap> {
    let key = Key::of_function(function.code);
    let block = key.algorithm.block_length();
    let unit = mode.unit(block);
    let Some(mut message) = message(cpu, source, unit)? else { return Ok(()) };

    let parameters = cpu.register_operand(PARAMETERS);
    let (key_at, chain_at) = match mode {
        Mode::Independent { .. } => (parameters, None),
        Mode::Tweaked { .. } => (parameters, Some(cpu.after(parameters, key.length() as u64))),
        _ => (cpu.after(parameters, block as u64), Some(parameters)),
    };
    let chain = chain_at.map(|at| Chain::read(cpu, at, block)).transpose()?;
    let Some(cipher) = key.read(cpu, key_at)? else {
        cpu.psw.condition = 1;
        return Ok(());
    };
    process(cpu, target, &mut message, unit, ModeTransform { mode, cipher, chain })
}

/// Executes an instruction that replaces a message with the result of a block cipher.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the address of the result. `r2` is the first register
///   of the pair with the address and the length of the message.
/// - `instruction`: the operation code.
/// - `select`: returns the mode of operation for the function.
fn replace_message<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Rre,
    instruction: Opcode,
    select: impl FnOnce(&Cpu<A>, Function) -> Result<Mode, Trap>,
) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r1, op.r2])?;
    let Some(function) = Function::select(cpu, instruction)? else { return Ok(()) };
    let mode = select(cpu, function)?;
    process_with_cipher(cpu, Some(op.r1), op.r2, mode, function)
}

/// `KM`: enciphers or deciphers a message. Each block is independent, or its place changes
/// it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. See [`replace_message`].
pub(super) fn cipher_message<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    replace_message(cpu, op, KM, |_, Function { code, modifier: decipher }| {
        Ok(if code >= 50 { Mode::Tweaked { decipher } } else { Mode::Independent { decipher } })
    })
}

/// `KMC`: enciphers or deciphers a message with cipher block chaining, or makes pseudorandom
/// numbers.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. See [`replace_message`].
pub(super) fn cipher_message_with_chaining<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    replace_message(cpu, op, KMC, |_, Function { code, modifier: decipher }| {
        Ok(if code == 67 { Mode::Random } else { Mode::Chained { decipher } })
    })
}

/// `KMF`: enciphers or deciphers a message with cipher feedback. The high byte of the low
/// half of register 0 contains the number of bytes that go back.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. See [`replace_message`].
pub(super) fn cipher_message_with_cipher_feedback<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    replace_message(cpu, op, KMF, |cpu, Function { code, modifier: decipher }| {
        let unit = (cpu.register::<u32>(Register::new(0)) >> 24) as usize;
        if unit == 0 || unit > Key::of_function(code).algorithm.block_length() {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        Ok(Mode::CipherFeedback { decipher, unit })
    })
}

/// `KMO`: enciphers or deciphers a message with output feedback.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. See [`replace_message`].
pub(super) fn cipher_message_with_output_feedback<A: Arch>(
    cpu: &mut Cpu<A>,
    op: Rre,
) -> Result<(), Trap> {
    replace_message(cpu, op, KMO, |_, _| Ok(Mode::OutputFeedback))
}

/// `KMCTR`: enciphers or deciphers a message with the counters of the program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the address of the result. `r2` is the first register
///   of the pair with the address and the length of the message. `r3` contains the address
///   of the counters: one block for each block of the message.
pub(super) fn cipher_message_with_counter<A: Arch>(cpu: &mut Cpu<A>, op: RrfA) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r1, op.r2, op.r3])?;
    let Some(function) = Function::select(cpu, KMCTR)? else { return Ok(()) };
    let key = Key::of_function(function.code);
    let unit = key.algorithm.block_length();
    let Some(mut message) = message(cpu, op.r2, unit)? else { return Ok(()) };
    let parameters = cpu.register_operand(PARAMETERS);
    let Some(cipher) = key.read(cpu, parameters)? else {
        cpu.psw.condition = 1;
        return Ok(());
    };
    let counters = cpu.register_operand(op.r3);
    let transform = CounterTransform { cipher, register: op.r3, counters };
    process(cpu, Some(op.r1), &mut message, unit, transform)
}

/// `KMAC`: calculates the authentication code of the full blocks of a message.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the first register of the pair with the address and the
///   length of the message.
pub(super) fn compute_authentication_code<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r2])?;
    let Some(function) = Function::select_plain(cpu, KMAC)? else { return Ok(()) };
    process_with_cipher(cpu, None, op.r2, Mode::Authenticate, function)
}

/// Returns the algorithm of a message digest.
///
/// - `code`: the function code.
fn digest(code: u8) -> Digest {
    match code {
        1 => Digest::Sha1,
        2 => Digest::Sha256,
        _ => Digest::Sha512,
    }
}

/// `KIMD`: processes the full blocks of a message with the algorithm of a message digest, or
/// of the authentication code of the Galois counter mode.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the first register of the pair with the address and the
///   length of the message.
pub(super) fn compute_intermediate_digest<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r2])?;
    let Some(function) = Function::select_plain(cpu, KIMD)? else { return Ok(()) };
    let parameters = cpu.register_operand(PARAMETERS);
    if function.code == 65 {
        let unit = 16;
        let Some(mut message) = message(cpu, op.r2, unit)? else { return Ok(()) };
        cpu.span(parameters, 16, Access::Store)?;
        let (mut chain, mut key) = ([0; 16], [0; 16]);
        cpu.fetch_array(parameters, &mut chain)?;
        cpu.fetch_array(cpu.after(parameters, 16), &mut key)?;
        let transform = GaloisTransform { key, at: parameters, chain };
        return process(cpu, None, &mut message, unit, transform);
    }
    let digest = digest(function.code);
    let unit = digest.block_length();
    let Some(mut message) = message(cpu, op.r2, unit)? else { return Ok(()) };
    let chain = Chain::read(cpu, parameters, digest.state_length())?;
    process(cpu, None, &mut message, unit, DigestTransform { digest, chain })
}

/// `KLMD`: processes the last part of a message, and completes the message digest. The
/// parameter block contains the number of bits in the message after the chaining value.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r2` is the first register of the pair with the address and the
///   length of the message.
pub(super) fn compute_last_digest<A: Arch>(cpu: &mut Cpu<A>, op: Rre) -> Result<(), Trap> {
    require_pairs(cpu, &[op.r2])?;
    let Some(function) = Function::select_plain(cpu, KLMD)? else { return Ok(()) };
    let digest = digest(function.code);
    let unit = digest.block_length();
    let parameters = cpu.register_operand(PARAMETERS);
    let mut message = LongOperand::read(cpu, op.r2, LengthSize::AddressMode)?;
    if message.length >= unit as u64 {
        let chain = Chain::read(cpu, parameters, digest.state_length())?;
        process(cpu, None, &mut message, unit, DigestTransform { digest, chain })?;
        if cpu.psw.condition != 0 {
            return Ok(());
        }
    }

    let mut chain = Chain::read(cpu, parameters, digest.state_length())?;
    let mut count = [0; 16];
    let count = &mut count[..digest.count_length()];
    cpu.fetch_bytes(cpu.after(parameters, chain.length as u64), count)?;
    let mut end = [0; LONGEST_DIGEST_BLOCK];
    let end = &mut end[..message.length as usize];
    if !end.is_empty() {
        cpu.fetch_bytes(message.location(), end)?;
    }
    digest.complete(chain.bytes(), end, count);
    chain.store(cpu)?;
    message.advance(cpu, message.length);
    cpu.psw.condition = 0;
    Ok(())
}
