// SPDX-License-Identifier: QPL-1.0
// TRANSACT.C   (C) Copyright "Fish" (David B. Trout), 2017-2021
//              (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2021-2023
// TRANSACT.H   (C) Copyright Bob Wood, 2019-2020
//              (C) and others 2020-2021
// Translated to Rust from transact.c and transact.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The transactional-execution facilities. The instructions start and end a transaction, and
//! the `transaction` module contains its rules.

use crate::access::Access;
use crate::arch::{Arch, Cr0, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Rre, Rxy, S, Sil};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::{Six, Two};
use crate::program::{ProgramCode, Trap};
use crate::transaction::{Abort, BLOCK_SIZE, Controls, Start};

/// The name of [`TransactionalExecution`].
const NAME: &str = "transactional-execution";
/// The bit of the controls that permits changes of access registers.
const ALLOW_ACCESS_REGISTERS: u16 = 0x0008;
/// The bit of the controls that permits floating-point and vector instructions.
const ALLOW_FLOAT: u16 = 0x0004;
/// The bits of the controls that select the filter for program interruptions.
const FILTER: u16 = 0x0003;
/// The abort codes up to this one are for the CPU.
const LAST_RESERVED_CODE: u64 = 255;

/// The transactional-execution facility.
#[derive(Clone, Copy, Debug)]
pub struct TransactionalExecution;

impl Feature<ZArch> for TransactionalExecution {
    fn name(&self) -> &'static str {
        NAME
    }

    fn facilities(&self) -> &'static [u16] {
        &[73]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xB2EC), "ETND", extract_nesting_depth);
        set.add(Two(0xB2F8), "TEND", transaction_end);
        set.add(Two(0xB2FC), "TABORT", transaction_abort);
        set.add(Six(0xE3, 0x25), "NTSTG", nontransactional_store);
        set.add(Two(0xE560), "TBEGIN", transaction_begin);
    }
}

/// The constrained-transactional-execution facility. A constrained transaction has strict
/// rules, and the CPU makes sure that it completes at some time.
#[derive(Clone, Copy, Debug)]
pub struct ConstrainedTransactionalExecution;

impl Feature<ZArch> for ConstrainedTransactionalExecution {
    fn name(&self) -> &'static str {
        "constrained-transactional-execution"
    }

    fn facilities(&self) -> &'static [u16] {
        &[50]
    }

    fn requires(&self) -> &'static [&'static str] {
        &[NAME]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Two(0xE561), "TBEGINC", transaction_begin_constrained);
    }
}

/// Causes an exception if the control program does not permit transactions.
///
/// - `cpu`: the CPU that executes the instruction.
fn require_transactions<A: Arch>(cpu: &Cpu<A>) -> Result<(), Trap> {
    if cpu.control[0] & Cr0::TRANSACTIONS == 0 {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    Ok(())
}

/// `ETND`: loads the nesting depth of the transaction into the right half of a register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the register.
fn extract_nesting_depth(cpu: &mut Cpu<ZArch>, op: Rre) -> Result<(), Trap> {
    require_transactions(cpu)?;
    cpu.set_register(op.r1, cpu.transaction.depth());
    Ok(())
}

/// `TBEGIN`: starts a transaction. The first operand is the place of the diagnostic block. The
/// second operand contains the registers that an abort restores, and the controls.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn transaction_begin(cpu: &mut Cpu<ZArch>, op: Sil) -> Result<(), Trap> {
    cpu.require_no_execute()?;
    require_transactions(cpu)?;
    let fields = op.i2 as u16;
    let filter = (fields & FILTER) as u8;
    if filter == 3 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let mut block = None;
    if op.a1.base.number() != 0 {
        let at = cpu.diagnostic_space(cpu.operand(op.a1));
        cpu.require_alignment(at.address, 8)?;
        // Only the outermost transaction uses the block.
        if !cpu.transaction.is_active() {
            cpu.span(at, BLOCK_SIZE, Access::Store)?;
            block = Some(at);
        }
    }
    let controls = Controls {
        access_registers: fields & ALLOW_ACCESS_REGISTERS != 0,
        float: fields & ALLOW_FLOAT != 0,
        filter,
    };
    let save_mask = (fields >> 8) as u8;
    cpu.begin_transaction(Start { controls, save_mask, block, is_constrained: false })
}

/// `TBEGINC`: starts a constrained transaction. In a transaction, it adds a level that is not
/// constrained.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. See [`transaction_begin`]. There is no diagnostic block and no filter.
fn transaction_begin_constrained(cpu: &mut Cpu<ZArch>, op: Sil) -> Result<(), Trap> {
    cpu.require_no_execute()?;
    require_transactions(cpu)?;
    if op.a1.base.number() != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let fields = op.i2 as u16;
    let controls =
        Controls { access_registers: fields & ALLOW_ACCESS_REGISTERS != 0, ..Controls::default() };
    let save_mask = (fields >> 8) as u8;
    cpu.begin_transaction(Start { controls, save_mask, block: None, is_constrained: true })
}

/// `TEND`: ends the innermost level of a transaction. Condition code 2 tells that there is no
/// transaction.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the instruction has no operands.
fn transaction_end(cpu: &mut Cpu<ZArch>, _op: S) -> Result<(), Trap> {
    cpu.require_no_execute()?;
    require_transactions(cpu)?;
    if !cpu.transaction.is_active() {
        cpu.psw.condition = 2;
        return Ok(());
    }
    cpu.end_transaction()
}

/// `TABORT`: aborts a transaction. The address of the second operand is the abort code.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operand.
fn transaction_abort(cpu: &mut Cpu<ZArch>, op: S) -> Result<(), Trap> {
    cpu.require_no_execute()?;
    let code = cpu.address(op.a2);
    if code <= LAST_RESERVED_CODE {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    if !cpu.transaction.is_active() {
        return Err(ProgramCode::SPECIAL_OPERATION.into());
    }
    Err(cpu.transaction.request(Abort::program(code)))
}

/// `NTSTG`: stores a doubleword. An abort of the transaction does not remove the value.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn nontransactional_store(cpu: &mut Cpu<ZArch>, op: Rxy) -> Result<(), Trap> {
    let value = cpu.register::<u64>(op.r1);
    cpu.store_nontransactionally(cpu.operand(op.a2), value)
}
