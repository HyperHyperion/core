// SPDX-License-Identifier: QPL-1.0
// DYNCRYPT.C   (c) Bernard van der Helm, 2003-2011
//                              (C) Copyright Bernard van der Helm, 2003-2011
// Translated to Rust from dyncrypt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The message-security assist: ciphers, message digests, authentication codes and random
//! numbers.
//!
//! The crate `hh-crypto` contains the algorithms. This module reads the operands from the
//! registers and main storage, and supplies the functions of each extension.

mod computation;
mod keys;
mod messages;
mod random;

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::Register;
use crate::instruction_set::Opcode::Two;
use crate::instruction_set::{Installer, Opcode};
use crate::program::{ProgramCode, Trap};

/// The operation codes of the instructions.
const KMAC: Opcode = Two(0xB91E);
const PCKMO: Opcode = Two(0xB928);
const KMF: Opcode = Two(0xB92A);
const KMO: Opcode = Two(0xB92B);
const PCC: Opcode = Two(0xB92C);
const KMCTR: Opcode = Two(0xB92D);
const KM: Opcode = Two(0xB92E);
const KMC: Opcode = Two(0xB92F);
const PRNO: Opcode = Two(0xB93C);
const KIMD: Opcode = Two(0xB93E);
const KLMD: Opcode = Two(0xB93F);

/// The function codes for DEA and TDEA. Each list of a new instruction starts with the query
/// function, which has the code 0.
const DEA: [u8; 4] = [0, 1, 2, 3];
/// The function codes for all block ciphers, with and without protected keys.
const ALL_CIPHERS: [u8; 13] = [0, 1, 2, 3, 9, 10, 11, 18, 19, 20, 26, 27, 28];

/// The functions that the facility and each extension add.
const FUNCTIONS: [&[(Opcode, &[u8])]; 6] = [
    &[(KM, &DEA), (KMC, &DEA), (KMAC, &DEA), (KIMD, &[0, 1]), (KLMD, &[0, 1])],
    &[(KM, &[18]), (KMC, &[18, 67]), (KIMD, &[2]), (KLMD, &[2])],
    &[(KM, &[19, 20]), (KMC, &[19, 20]), (KIMD, &[3]), (KLMD, &[3])],
    &[
        (KM, &[9, 10, 11, 26, 27, 28]),
        (KMC, &[9, 10, 11, 26, 27, 28]),
        (KMAC, &[9, 10, 11]),
        (PCKMO, &[0, 1, 2, 3, 18, 19, 20]),
    ],
    &[
        (KM, &[50, 52, 58, 60]),
        (KMAC, &[18, 19, 20, 26, 27, 28]),
        (KIMD, &[65]),
        (KMF, &ALL_CIPHERS),
        (KMO, &ALL_CIPHERS),
        (KMCTR, &ALL_CIPHERS),
        (PCC, &ALL_CIPHERS),
        (PCC, &[50, 52, 58, 60]),
    ],
    &[(PRNO, &[0, 3, 112, 114])],
];

/// The names of the facility and its extensions.
const NAMES: [&str; 6] = [
    "message-security-assist",
    "message-security-assist-1",
    "message-security-assist-2",
    "message-security-assist-3",
    "message-security-assist-4",
    "message-security-assist-5",
];

/// The message-security assist, or one of its extensions. The query functions show which
/// extensions are on. Extensions 1 and 2 have no facility bit.
///
/// - `EXTENSION`: the number of the extension, or zero for the facility itself.
#[derive(Clone, Copy, Debug)]
pub struct MessageSecurity<const EXTENSION: usize>;

impl<A: Arch, const EXTENSION: usize> Feature<A> for MessageSecurity<EXTENSION> {
    fn name(&self) -> &'static str {
        NAMES[EXTENSION]
    }

    fn facilities(&self) -> &'static [u16] {
        const { [&[17], &[] as &[u16], &[], &[76], &[77], &[57]][EXTENSION] }
    }

    fn requires(&self) -> &'static [&'static str] {
        match EXTENSION {
            0 => &[],
            // Extensions 3 and 5 are independent. Each other extension needs the one before it.
            5 => &NAMES[2..3],
            _ => &NAMES[EXTENSION - 1..EXTENSION],
        }
    }

    fn install(&self, set: &mut Installer<A>) {
        for (opcode, codes) in FUNCTIONS[EXTENSION] {
            set.add_functions(*opcode, codes);
        }
        match EXTENSION {
            0 => {
                set.add(KM, "KM", messages::cipher_message);
                set.add(KMC, "KMC", messages::cipher_message_with_chaining);
                set.add(KMAC, "KMAC", messages::compute_authentication_code);
                set.add(KIMD, "KIMD", messages::compute_intermediate_digest);
                set.add(KLMD, "KLMD", messages::compute_last_digest);
            }
            3 => set.add(PCKMO, "PCKMO", keys::protect_key),
            4 => {
                set.add(KMF, "KMF", messages::cipher_message_with_cipher_feedback);
                set.add(KMO, "KMO", messages::cipher_message_with_output_feedback);
                set.add(KMCTR, "KMCTR", messages::cipher_message_with_counter);
                set.add(PCC, "PCC", computation::perform_computation);
            }
            5 => set.add(PRNO, "PRNO", random::perform_random_number_operation),
            _ => {}
        }
    }
}

/// The register that contains the address of the parameter block.
const PARAMETERS: Register = Register::new(1);

/// The function that register 0 selects.
#[derive(Clone, Copy, Debug)]
struct Function {
    /// The function code.
    code: u8,
    /// The modifier bit. It selects one of two operations.
    modifier: bool,
}

impl Function {
    /// Reads the function from register 0.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn read<A: Arch>(cpu: &Cpu<A>) -> Self {
        let control: u32 = cpu.register(Register::new(0));
        Self { code: control as u8 & 0x7F, modifier: control & 0x80 != 0 }
    }

    /// Reads the function from register 0, and examines it. The query function is then complete, and the
    /// result is `None`.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `instruction`: the operation code.
    fn select<A: Arch>(cpu: &mut Cpu<A>, instruction: Opcode) -> Result<Option<Self>, Trap> {
        let function = Self::read(cpu);
        let installed = cpu.instructions().functions(instruction);
        if installed << function.code >> 127 == 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        if function.code != 0 {
            return Ok(Some(function));
        }
        let at = cpu.register_operand(PARAMETERS);
        cpu.store_array(at, &installed.to_be_bytes())?;
        cpu.psw.condition = 0;
        Ok(None)
    }

    /// The same as [`Function::select`], for an instruction that has no modifier bit. The bit
    /// must be zero also for the query function.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `instruction`: the operation code.
    fn select_plain<A: Arch>(cpu: &mut Cpu<A>, instruction: Opcode) -> Result<Option<Self>, Trap> {
        if Self::read(cpu).modifier {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        Self::select(cpu, instruction)
    }
}

/// Causes a specification exception if a register is not the first of a pair, or is
/// register 0.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `registers`: the registers.
fn require_pairs<A: Arch>(cpu: &Cpu<A>, registers: &[Register]) -> Result<(), Trap> {
    registers.iter().try_for_each(|&register| {
        if register.index() == 0 {
            return Err(ProgramCode::SPECIFICATION.into());
        }
        cpu.require_even(register)
    })
}
