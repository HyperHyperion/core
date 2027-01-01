// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The computations that the program does one time for each message.

use hh_crypto::{LONGEST_BLOCK, multiply_by_power_of_x};

use super::keys::Key;
use super::{Function, PARAMETERS, PCC};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Rre;
use crate::program::{ProgramCode, Trap};

/// `PCC`: completes an authentication code, or calculates the first tweak for a part of a
/// message.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operand fields.
pub(super) fn perform_computation<A: Arch>(cpu: &mut Cpu<A>, _op: Rre) -> Result<(), Trap> {
    let Some(function) = Function::select(cpu, PCC)? else { return Ok(()) };
    if function.modifier {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let key = Key::of_function(function.code);
    cpu.psw.condition = if function.code >= 50 {
        compute_tweak(cpu, key)?
    } else {
        complete_authentication_code(cpu, key)?
    };
    Ok(())
}

/// Calculates the authentication code after the last block, which can be shorter than the
/// other blocks. It returns the condition code.
///
/// The parameter block contains the number of bits in the last block, seven bytes that have
/// no function, the last block, the chaining value and the key.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `key`: the type of the key.
fn complete_authentication_code<A: Arch>(cpu: &mut Cpu<A>, key: Key) -> Result<u8, Trap> {
    let block = key.algorithm.block_length();
    let parameters = cpu.register_operand(PARAMETERS);
    let chain_at = cpu.after(parameters, 8 + block as u64);
    let target = cpu.span(chain_at, block as u64, Access::Store)?;
    let mut bytes = [0; 8 + 2 * LONGEST_BLOCK];
    let bytes = &mut bytes[..8 + 2 * block];
    cpu.fetch_bytes(parameters, bytes)?;
    let Some(cipher) = key.read(cpu, cpu.after(parameters, bytes.len() as u64))? else {
        return Ok(1);
    };
    let bits = usize::from(bytes[0]);
    if bits > 8 * block {
        return Ok(2);
    }
    let (last, chain) = bytes[8..].split_at_mut(block);
    cipher.complete_authentication(chain, last, bits);
    cpu.write_span(target, chain)?;
    Ok(0)
}

/// Calculates the tweak for a block of a message. It returns the condition code.
///
/// The parameter block contains the key and four fields: the tweak of the message, the number
/// of the block, the number of bits of it that the instruction processed, and the result.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `key`: the type of the key.
fn compute_tweak<A: Arch>(cpu: &mut Cpu<A>, key: Key) -> Result<u8, Trap> {
    /// The number of bits in the number of the block.
    const ALL_BITS: u128 = 128;
    let parameters = cpu.register_operand(PARAMETERS);
    let fields_at = cpu.after(parameters, key.length() as u64);
    let target = cpu.span(cpu.after(fields_at, 32), 32, Access::Store)?;
    let mut fields = [0; 64];
    cpu.fetch_array(fields_at, &mut fields)?;
    let Some(cipher) = key.read(cpu, parameters)? else { return Ok(1) };
    let (&mut [mut start, number, processed, previous], _) = fields.as_chunks_mut() else {
        unreachable!("the fields have 64 bytes");
    };
    let (number, processed) = (u128::from_be_bytes(number), u128::from_be_bytes(processed));
    cipher.encrypt(&mut start);

    let tweak = if number == 0 {
        start
    } else if processed >= ALL_BITS {
        return Ok(2);
    } else {
        // This instruction always processes all bits. But the program can supply the partial
        // result of a different CPU.
        let partial = if processed == 0 { start } else { previous };
        multiply_by_power_of_x(partial, number & u128::MAX >> processed)
    };
    let mut result = [0; 32];
    result[..16].copy_from_slice(&ALL_BITS.to_be_bytes());
    result[16..].copy_from_slice(&tweak);
    cpu.write_span(target, &result)?;
    Ok(0)
}
