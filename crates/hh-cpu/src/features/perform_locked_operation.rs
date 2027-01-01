// SPDX-License-Identifier: QPL-1.0
// PLO.C        (C) Copyright Jan Jaeger, 2000-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// GENERAL2.C   (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2022
// UPT & CFC                (C) Copyright Peter Kuschnerus, 1999-2009
// Translated to Rust from plo.c and general2.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The perform-locked-operation facility: the `PLO` instruction.

use std::sync::Arc;

use crate::access::Access;
use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, SsE};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::One;
use crate::program::{ProgramCode, Trap};
use crate::psw::Psw;
use crate::space::{Location, Space};

/// The perform-locked-operation facility.
///
/// - `WIDE`: true for z/Architecture, which has operands in 64-bit registers and
///   operands of 16 bytes.
#[derive(Clone, Copy, Debug)]
pub struct PerformLockedOperation<const WIDE: bool>;

impl<A: Arch, const WIDE: bool> Feature<A> for PerformLockedOperation<WIDE> {
    fn name(&self) -> &'static str {
        "perform-locked-operation"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(One(0xEE), "PLO", perform_locked_operation::<A, WIDE>);
    }
}

/// The bit of register 0 that asks if the CPU has a function.
const TEST: u32 = 0x100;
/// The bits of register 0 that must be zero.
const RESERVED: u32 = 0xFFFF_FE00;

/// What the instruction does if the comparison is equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Loads the fourth operand.
    Load,
    /// Replaces the second operand.
    Swap,
    /// Compares also the fourth operand, and replaces both.
    DoubleSwap,
    /// Replaces the second operand, and stores the third operand at the fourth.
    SwapAndStore,
    /// Replaces the second operand, and stores this number of values from the parameter
    /// list.
    SwapAndStoreList(usize),
}

/// The place of a number: a register or main storage.
#[derive(Clone, Copy, Debug)]
enum Place {
    Register(Register),
    /// The location, and the token for its address space if the parameter list has one.
    Storage(Location, Option<u32>),
}

/// A function of the instruction, with its operands.
#[derive(Clone, Copy, Debug)]
struct Function {
    action: Action,
    /// The number of bytes in each number.
    size: u64,
    /// True if the numbers are in registers, and false if they are in the parameter
    /// list.
    uses_registers: bool,
}

impl Function {
    /// Finds a function. It returns `None` if the CPU does not have the function.
    ///
    /// - `code`: the function code.
    /// - `is_wide`: true if the CPU has the functions of z/Architecture.
    fn decode(code: u8, is_wide: bool) -> Option<Self> {
        let action = match code / 4 {
            0 => Action::Load,
            1 => Action::Swap,
            2 => Action::DoubleSwap,
            3 => Action::SwapAndStore,
            4 => Action::SwapAndStoreList(2),
            5 => Action::SwapAndStoreList(3),
            _ => return None,
        };
        let (size, uses_registers) = match code % 4 {
            0 => (4, true),
            1 => (8, false),
            2 if is_wide => (8, true),
            3 if is_wide => (16, false),
            _ => return None,
        };
        Some(Self { action, size, uses_registers })
    }

    /// Reads a number.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `place`: the place of the number.
    fn read<A: Arch>(self, cpu: &mut Cpu<A>, place: Place) -> Result<u128, Trap> {
        match place {
            Place::Register(register) if self.size == 4 => Ok(cpu.register::<u32>(register).into()),
            Place::Register(register) => Ok(cpu.register::<u64>(register).into()),
            Place::Storage(at, token) => {
                select_space(cpu, at, token);
                let mut bytes = [0; 16];
                cpu.fetch_bytes(at, &mut bytes[16 - self.size as usize..])?;
                Ok(u128::from_be_bytes(bytes))
            }
        }
    }

    /// Writes a number.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `place`: the place for the number.
    /// - `value`: the number.
    fn write<A: Arch>(self, cpu: &mut Cpu<A>, place: Place, value: u128) -> Result<(), Trap> {
        match place {
            Place::Register(register) if self.size == 4 => cpu.set_register(register, value as u32),
            Place::Register(register) => cpu.set_register(register, value as u64),
            Place::Storage(at, token) => {
                select_space(cpu, at, token);
                cpu.store_bytes(at, &value.to_be_bytes()[16 - self.size as usize..])?;
            }
        }
        Ok(())
    }

    /// Examines the addresses and the register numbers.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the operands.
    fn examine<A: Arch>(self, cpu: &Cpu<A>, op: SsE) -> Result<(), Trap> {
        cpu.require_alignment(cpu.address(op.a2), self.size)?;
        // `Swap` with registers has no fourth operand.
        if !(self.uses_registers && self.action == Action::Swap) {
            cpu.require_alignment(cpu.address(op.a4), self.size.min(8))?;
        }
        if self.uses_registers && self.action != Action::Load {
            cpu.require_even(op.r1)?;
        }
        if self.uses_registers && self.action == Action::DoubleSwap {
            cpu.require_even(op.r3)?;
        }
        Ok(())
    }

    /// Does the function, and returns the condition code. The caller holds the lock.
    ///
    /// - `WIDE`: true if the addresses in the parameter list have 64 bits.
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the operands.
    fn execute<A: Arch, const WIDE: bool>(self, cpu: &mut Cpu<A>, op: SsE) -> Result<u8, Trap> {
        let list = cpu.operand(op.a4);
        // Each number is at the right of a field of 16 bytes in the list.
        let in_list = |cpu: &Cpu<A>, end| Place::Storage(cpu.after(list, end - self.size), None);
        // Selects a register, or the field of the list that ends at an offset.
        let select = |cpu: &Cpu<A>, register, end| {
            if self.uses_registers { Place::Register(register) } else { in_list(cpu, end) }
        };
        let comparand = select(cpu, op.r1, 16);
        let replacement = select(cpu, op.r1.next(), 32);
        let second = Place::Storage(cpu.operand(op.a2), None);

        let current = self.read(cpu, second)?;
        if self.read(cpu, comparand)? != current {
            self.write(cpu, comparand, current)?;
            return Ok(1);
        }

        // The fourth operand, if it is not in the list of stores.
        let fourth = |cpu: &mut Cpu<A>| {
            if self.uses_registers {
                return Ok::<_, Trap>(Place::Storage(list, None));
            }
            self.place_in_list::<A, WIDE>(cpu, list, op.r3, 64)
        };
        // The values and their places, in the sequence of the stores. The CPU changes
        // the second operand last.
        let mut stores = [(second, 0); 4];
        let mut count = 0;
        let mut add = |place, value| {
            stores[count] = (place, value);
            count += 1;
        };
        match self.action {
            Action::Load => {
                let fourth = fourth(cpu)?;
                let value = self.read(cpu, fourth)?;
                let third = select(cpu, op.r3, 48);
                self.write(cpu, third, value)?;
                return Ok(0);
            }
            Action::Swap => {}
            Action::DoubleSwap => {
                let fourth = fourth(cpu)?;
                let current = self.read(cpu, fourth)?;
                let comparand = select(cpu, op.r3, 48);
                if self.read(cpu, comparand)? != current {
                    self.write(cpu, comparand, current)?;
                    return Ok(2);
                }
                let replacement = select(cpu, op.r3.next(), 64);
                add(fourth, self.read(cpu, replacement)?);
            }
            Action::SwapAndStore => {
                let third = select(cpu, op.r3, 64);
                let value = self.read(cpu, third)?;
                add(fourth(cpu)?, value);
            }
            Action::SwapAndStoreList(count) => {
                for end in (64..).step_by(32).take(count) {
                    let value = self.read(cpu, in_list(cpu, end))?;
                    add(self.place_in_list::<A, WIDE>(cpu, list, op.r3, end)?, value);
                }
            }
        }
        add(second, self.read(cpu, replacement)?);

        // Find each exception before the first change to storage.
        for &(place, _) in &stores[..count] {
            if let Place::Storage(at, token) = place {
                select_space(cpu, at, token);
                cpu.span(at, self.size, Access::Store)?;
            }
        }
        for &(place, value) in &stores[..count] {
            self.write(cpu, place, value)?;
        }
        Ok(0)
    }

    /// Reads the place of an operand from the parameter list: a token for its address
    /// space, and its address. The CPU uses the token only in the access-register mode.
    ///
    /// - `WIDE`: true if the address has 64 bits. Otherwise, it has 32 bits and is at
    ///   the right of its field.
    /// - `cpu`: the CPU that executes the instruction.
    /// - `list`: the place of the parameter list.
    /// - `register`: the access register that receives the token.
    /// - `offset`: the offset of the fields in the list.
    fn place_in_list<A: Arch, const WIDE: bool>(
        self,
        cpu: &mut Cpu<A>,
        list: Location,
        register: Register,
        offset: u64,
    ) -> Result<Place, Trap> {
        let mut token = None;
        if A::translates(&cpu.psw) && cpu.psw.space == Psw::ACCESS_REGISTER_MODE {
            if register.index() == 0 {
                return Err(ProgramCode::SPECIFICATION.into());
            }
            token = Some(cpu.fetch(cpu.after(list, offset + 4))?);
        }
        let address = if WIDE {
            cpu.fetch::<u64>(cpu.after(list, offset + 8))?
        } else {
            cpu.fetch::<u32>(cpu.after(list, offset + 12))?.into()
        };
        let address = cpu.wrap(address);
        cpu.require_alignment(address, self.size)?;
        Ok(Place::Storage(Space::from(register).at(address), token))
    }
}

/// Loads the access register for an operand that has a token in the parameter list.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `at`: the place of the operand.
/// - `token`: the token.
fn select_space<A: Arch>(cpu: &mut Cpu<A>, at: Location, token: Option<u32>) {
    if let (Some(token), Some((register, _))) = (token, at.space.register()) {
        cpu.set_access_register(register, token);
    }
}

/// `PLO`: does one of the functions of [`Action`] while it holds a lock. Register 0
/// selects the function, and register 1 the lock.
///
/// - `WIDE`: true if the CPU has the functions of z/Architecture.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `a4` is the address of the fourth operand, or of the parameter
///   list.
fn perform_locked_operation<A: Arch, const WIDE: bool>(
    cpu: &mut Cpu<A>,
    op: SsE,
) -> Result<(), Trap> {
    let control: u32 = cpu.register(Register::new(0));
    if control & RESERVED != 0 {
        return Err(ProgramCode::SPECIFICATION.into());
    }
    let function = Function::decode(control as u8, WIDE);
    if control & TEST != 0 {
        cpu.psw.condition = if function.is_some() { 0 } else { 3 };
        return Ok(());
    }
    let function = function.ok_or(ProgramCode::SPECIFICATION)?;
    function.examine(cpu, op)?;
    // A copy of the pointer lets the CPU change its registers while it holds the lock.
    let storage = Arc::clone(&cpu.storage);
    let _guard = storage.program_locks().lock(cpu.address_register(Register::new(1)));
    cpu.psw.condition = function.execute::<A, WIDE>(cpu, op)?;
    Ok(())
}
