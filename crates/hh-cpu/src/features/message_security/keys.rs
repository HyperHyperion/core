// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The keys in the parameter block, and the instruction that protects a key.

use hh_crypto::{Algorithm, Cipher, LONGEST_KEY, LONGEST_PATTERN, WrappingKeys};

use super::{Function, PARAMETERS, PCKMO};
use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::format::Rre;
use crate::program::Trap;
use crate::space::Location;

/// A buffer for a key and its verification pattern.
type Buffer = [u8; LONGEST_KEY + LONGEST_PATTERN];

/// A key in the parameter block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    /// The algorithm that uses the key.
    pub algorithm: Algorithm,
    /// The key is protected, and a verification pattern follows it.
    pub is_protected: bool,
}

impl Key {
    /// Returns the type of key that a function needs. All instructions use the same codes.
    ///
    /// - `code`: a function code of a block cipher.
    pub fn of_function(code: u8) -> Self {
        let algorithm = match code & !8 {
            1 => Algorithm::Dea,
            2 => Algorithm::Tdea128,
            3 | 67 => Algorithm::Tdea192,
            18 | 50 => Algorithm::Aes128,
            19 => Algorithm::Aes192,
            _ => Algorithm::Aes256,
        };
        Self { algorithm, is_protected: code & 8 != 0 }
    }

    /// Returns the number of bytes of the key and the verification pattern.
    pub fn length(self) -> usize {
        let pattern =
            if self.is_protected { WrappingKeys::pattern_length(self.algorithm) } else { 0 };
        self.algorithm.key_length() + pattern
    }

    /// Reads a key, and prepares the cipher. The result is `None` if the current wrapping
    /// key does not protect the key. The instruction then sets condition code 1.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `at`: the place of the key.
    pub fn read<A: Arch>(self, cpu: &mut Cpu<A>, at: Location) -> Result<Option<Cipher>, Trap> {
        let mut bytes: Buffer = [0; _];
        let bytes = &mut bytes[..self.length()];
        cpu.fetch_bytes(at, bytes)?;
        let (key, pattern) = bytes.split_at_mut(self.algorithm.key_length());
        if self.is_protected {
            let wrapping_keys = cpu.system().wrapping_keys();
            if pattern != wrapping_keys.pattern(self.algorithm) {
                return Ok(None);
            }
            wrapping_keys.unwrap(self.algorithm, key);
        }
        Ok(Some(Cipher::new(self.algorithm, key)))
    }
}

/// `PCKMO`: protects the key in the parameter block, and stores the verification pattern
/// after it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operand fields.
pub(super) fn protect_key<A: Arch>(cpu: &mut Cpu<A>, _op: Rre) -> Result<(), Trap> {
    cpu.require_supervisor()?;
    // The instruction does not change the condition code.
    let condition = cpu.psw.condition;
    let function = Function::select_plain(cpu, PCKMO)?;
    cpu.psw.condition = condition;
    let Some(function) = function else { return Ok(()) };

    let Key { algorithm, .. } = Key::of_function(function.code);
    let wrapping_keys = cpu.system().wrapping_keys();
    let pattern = wrapping_keys.pattern(algorithm);
    let length = algorithm.key_length();
    let at = cpu.register_operand(PARAMETERS);
    let span = cpu.span(at, (length + pattern.len()) as u64, Access::Store)?;
    let mut bytes: Buffer = [0; _];
    let bytes = &mut bytes[..length + pattern.len()];
    cpu.fetch_bytes(at, &mut bytes[..length])?;
    wrapping_keys.wrap(algorithm, &mut bytes[..length]);
    bytes[length..].copy_from_slice(pattern);
    cpu.write_span(span, bytes)
}
