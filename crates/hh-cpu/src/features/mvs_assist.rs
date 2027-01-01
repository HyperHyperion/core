// SPDX-License-Identifier: QPL-1.0
// ASSIST.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from assist.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The MVS assists: instructions that do frequent work of the MVS control program.
//!
//! The control program keeps its data in the prefix area and in control blocks. These
//! instructions know the format of this data. If an instruction cannot do its work, it
//! branches to a routine of the control program that does the same work.

use crate::arch::{Arch, Esa390, S370, ZArch};
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{Register, Rre, Sse};
use crate::instruction_set::Installer;
use crate::instruction_set::Opcode::Two;
use crate::operand::Word;
use crate::program::Trap;
use crate::space::{Location, Space};

/// The MVS assists for locks, which all architectures have.
#[derive(Clone, Copy, Debug)]
pub struct MvsAssist;

impl<A: AssistState> Feature<A> for MvsAssist {
    fn name(&self) -> &'static str {
        "mvs-assist"
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Two(0xE503), "SVCA", |cpu: &mut Cpu<A>, _op: Sse| A::require_assist(cpu));
        set.add(Two(0xE504), "OLL", obtain_lock::<A, LocalLock>);
        set.add(Two(0xE505), "RLL", release_lock::<A, LocalLock>);
        set.add(Two(0xE506), "OCMS", obtain_lock::<A, CmsLock>);
        set.add(Two(0xE507), "RCMS", release_lock::<A, CmsLock>);
    }
}

/// The MVS assists that only S/370 has.
#[derive(Clone, Copy, Debug)]
pub struct MvsAssist370;

impl Feature<S370> for MvsAssist370 {
    fn name(&self) -> &'static str {
        "mvs-assist-370"
    }

    fn requires(&self) -> &'static [&'static str] {
        &["mvs-assist"]
    }

    fn install(&self, set: &mut Installer<S370>) {
        set.add(Two(0xB242), "ADDFRR", add_recovery_routine);
        set.add(Two(0xE502), "FIXPAGE", fix_page);
        set.add(Two(0xE508), "TRSVC", trace);
        set.add(Two(0xE509), "TRPGM", trace);
        set.add(Two(0xE50A), "TRSRB", trace);
        set.add(Two(0xE50B), "TRIO", trace);
        set.add(Two(0xE50C), "TRTSK", trace);
        set.add(Two(0xE50D), "TRRTN", trace);
    }
}

/// An architecture that tells which programs can use the assists.
pub trait AssistState: Arch {
    /// Causes an exception if the program is not permitted to use the assists.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn require_assist(cpu: &Cpu<Self>) -> Result<(), Trap> {
        cpu.require_supervisor()
    }
}

impl AssistState for S370 {
    /// A virtual machine runs in the problem state. VM sets a bit in control register 6 if
    /// the virtual machine can use the assists, and a different bit if the virtual machine
    /// itself is in the problem state.
    fn require_assist(cpu: &Cpu<Self>) -> Result<(), Trap> {
        const VIRTUAL_PROBLEM: u32 = 0x4000_0000;
        const VIRTUAL_ASSIST: u32 = 4;
        let control: u32 = cpu.control_register(Register::new(6));
        if control & (VIRTUAL_PROBLEM | VIRTUAL_ASSIST) == VIRTUAL_ASSIST {
            return Ok(());
        }
        cpu.require_supervisor()
    }
}

impl AssistState for Esa390 {}
impl AssistState for ZArch {}

/// The register that receives the address of the next instruction, if an instruction
/// branches to the control program.
const LINK: Register = Register::new(12);
/// The register that is zero if the instruction did its work. If not, it contains the address
/// of the routine.
const RESULT: Register = Register::new(13);
/// The program holds the local lock.
const HOLDS_LOCAL: u32 = 1;
/// The program holds a CMS (cross memory services) lock.
const HOLDS_CMS: u32 = 2;

/// Returns the place of an address in the current address space. In the access-register mode,
/// this is the primary address space.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `address`: the address.
/// - `distance`: the distance from the address.
fn place<A: Arch>(cpu: &Cpu<A>, address: u32, distance: u64) -> Location {
    let current = Space::from(Register::new(0));
    cpu.after(current.at(cpu.wrap(address.into())), distance)
}

/// The operands of an instruction for a lock.
struct LockOperands {
    /// The address of the address-space control block (ASCB).
    block: u32,
    /// The place of the word that shows the locks that the program holds. The address of the
    /// CPU is before it, and the address of the lock interface table is after it.
    held: Location,
}

impl LockOperands {
    /// Examines and reads the operands.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `op`: the two addresses.
    fn read<A: AssistState>(cpu: &mut Cpu<A>, op: Sse) -> Result<Self, Trap> {
        A::require_assist(cpu)?;
        let [block, held] =
            [op.a1, op.a2].map(|address| Space::from(Register::new(0)).at(cpu.address(address)));
        cpu.require_alignment(block.address | held.address, 4)?;
        Ok(Self { block: cpu.fetch(block)?, held })
    }

    /// Reads the address of the CPU, which the control program selected.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn cpu_address<A: Arch>(&self, cpu: &mut Cpu<A>) -> Result<u32, Trap> {
        cpu.fetch(cpu.after(self.held, -4_i64 as u64))
    }

    /// Branches to the routine of the control program.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `distance`: the distance of the address of the routine from the lock interface table.
    fn branch_to_routine<A: Arch>(&self, cpu: &mut Cpu<A>, distance: i64) -> Result<(), Trap> {
        let table = cpu.fetch(cpu.after(self.held, 4))?;
        let routine: u32 = cpu.fetch(place(cpu, table, distance as u64))?;
        cpu.set_register(LINK, cpu.psw.address as u32);
        cpu.set_register(RESULT, routine);
        cpu.branch(routine.into());
        Ok(())
    }
}

/// A type of lock. The word after the lock is its suspend queue: the work that waits for the
/// lock.
trait Lock: 'static {
    /// The bits that show the locks of a program that can obtain this lock. The other bits
    /// have no effect.
    const BEFORE: u32;
    /// The bits that the CPU examines before it obtains the lock.
    const EXAMINED_BEFORE: u32;
    /// The bits of a program that can release this lock.
    const HELD: u32;
    /// The bits that the CPU examines before it releases the lock.
    const EXAMINED_HELD: u32;
    /// The bit for this lock.
    const BIT: u32;
    /// The distance of the address of the routine that obtains the lock, from the lock
    /// interface table. The address of the routine that releases the lock is 4 bytes after it.
    const ROUTINE: i64;

    /// Returns the place of the lock.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `operands`: the operands.
    fn place<A: Arch>(cpu: &Cpu<A>, operands: &LockOperands) -> Location;

    /// Returns the value of the lock while the program holds it.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    /// - `operands`: the operands.
    fn owner<A: Arch>(cpu: &mut Cpu<A>, operands: &LockOperands) -> Result<u32, Trap>;
}

/// The lock of one address space. It contains the address of the CPU.
struct LocalLock;

impl Lock for LocalLock {
    const BEFORE: u32 = 0;
    const EXAMINED_BEFORE: u32 = 0;
    // The program must release its CMS lock first.
    const HELD: u32 = HOLDS_LOCAL;
    const EXAMINED_HELD: u32 = HOLDS_LOCAL | HOLDS_CMS;
    const BIT: u32 = HOLDS_LOCAL;
    const ROUTINE: i64 = -16;

    fn place<A: Arch>(cpu: &Cpu<A>, operands: &LockOperands) -> Location {
        place(cpu, operands.block, 0x80)
    }

    fn owner<A: Arch>(cpu: &mut Cpu<A>, operands: &LockOperands) -> Result<u32, Trap> {
        operands.cpu_address(cpu)
    }
}

/// A lock that all address spaces use. Register 11 contains its address. The lock contains
/// the address of the ASCB.
struct CmsLock;

impl Lock for CmsLock {
    // The program must obtain the local lock first.
    const BEFORE: u32 = HOLDS_LOCAL;
    const EXAMINED_BEFORE: u32 = HOLDS_LOCAL | HOLDS_CMS;
    const HELD: u32 = HOLDS_CMS;
    const EXAMINED_HELD: u32 = HOLDS_CMS;
    const BIT: u32 = HOLDS_CMS;
    const ROUTINE: i64 = -8;

    fn place<A: Arch>(cpu: &Cpu<A>, _operands: &LockOperands) -> Location {
        place(cpu, cpu.register(Register::new(11)), 0)
    }

    fn owner<A: Arch>(_cpu: &mut Cpu<A>, operands: &LockOperands) -> Result<u32, Trap> {
        Ok(operands.block)
    }
}

/// Changes a lock, if it has the expected value. Returns true if it did.
///
/// - `W`: the size of the lock, or of the lock and its suspend queue.
/// - `cpu`: the CPU that executes the instruction.
/// - `operands`: the operands.
/// - `lock`: the place of the lock.
/// - `values`: the expected value and the new value.
/// - `held`: the new word that shows the locks.
fn change_lock<A: Arch, W: Word>(
    cpu: &mut Cpu<A>,
    operands: &LockOperands,
    lock: Location,
    [expected, new]: [W; 2],
    held: u32,
) -> Result<bool, Trap> {
    // Cause the access exceptions of this word before the lock changes.
    cpu.change(operands.held, |word: u32| word)?;
    if cpu.compare_and_swap(lock, expected, new)? != expected {
        return Ok(false);
    }
    cpu.store(operands.held, held)?;
    cpu.set_register(RESULT, 0_u32);
    Ok(true)
}

/// Obtains a lock. If a different program holds the lock, the instruction branches.
///
/// - `L`: the type of the lock.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the address of a word that contains the address of the ASCB, and the address of
///   the word that shows the locks.
fn obtain_lock<A: AssistState, L: Lock>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    let operands = LockOperands::read(cpu, op)?;
    let held: u32 = cpu.fetch(operands.held)?;
    let owner = L::owner(cpu, &operands)?;
    let lock = L::place(cpu, &operands);
    if held & L::EXAMINED_BEFORE == L::BEFORE
        && change_lock(cpu, &operands, lock, [0, owner], held | L::BIT)?
    {
        return Ok(());
    }
    operands.branch_to_routine(cpu, L::ROUTINE)
}

/// Releases a lock. If other work waits for the lock, or if the program does not hold it, the
/// instruction branches.
///
/// The CPU examines the suspend queue and changes the lock as one interlocked operation. If
/// the address of the lock is not a multiple of eight, this is not possible. Then there are
/// two operations.
///
/// - `L`, `cpu`, `op`: see [`obtain_lock`].
fn release_lock<A: AssistState, L: Lock>(cpu: &mut Cpu<A>, op: Sse) -> Result<(), Trap> {
    let operands = LockOperands::read(cpu, op)?;
    let held: u32 = cpu.fetch(operands.held)?;
    let owner = L::owner(cpu, &operands)?;
    let lock = L::place(cpu, &operands);
    if held & L::EXAMINED_HELD == L::HELD {
        let held = held & !L::BIT;
        let is_released = if lock.address.is_multiple_of(8) {
            change_lock(cpu, &operands, lock, [u64::from(owner) << 32, 0], held)?
        } else {
            let queue: u32 = cpu.fetch(cpu.after(lock, 4))?;
            queue == 0 && change_lock(cpu, &operands, lock, [owner, 0], held)?
        };
        if is_released {
            return Ok(());
        }
    }
    operands.branch_to_routine(cpu, L::ROUTINE + 4)
}

/// Examines the operands of an instruction that makes a trace entry. Hyperion and this CPU
/// make no entry.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the two addresses.
fn trace(cpu: &mut Cpu<S370>, op: Sse) -> Result<(), Trap> {
    S370::require_assist(cpu)?;
    cpu.require_alignment(cpu.address(op.a1) | cpu.address(op.a2), 4)
}

/// Keeps a page in main storage. The CPU always lets the control program do the work, and
/// branches to its routine. Registers 14 and 15 contain the address of the next instruction
/// and the address of the routine.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the second address is for a word that contains the address of the parameter list.
fn fix_page(cpu: &mut Cpu<S370>, op: Sse) -> Result<(), Trap> {
    /// The place of the address of the routine in the parameter list.
    const ROUTINE: u64 = 0x34;
    S370::require_assist(cpu)?;
    let list: u32 = cpu.fetch(Space::INSTRUCTION.at(cpu.address(op.a2)))?;
    let list = Space::INSTRUCTION.at(cpu.wrap(list.into()));
    let routine: u32 = cpu.fetch(cpu.after(list, ROUTINE))?;
    cpu.set_register(Register::new(14), cpu.psw.address as u32);
    cpu.set_register(Register::new(15), routine);
    cpu.branch(routine.into());
    Ok(())
}

/// The data that a program gives when it adds a recovery routine.
mod entry_code {
    /// The routine can use all address spaces.
    pub const ALL_SPACES: u8 = 0x08;
    /// The routine uses the primary address space.
    pub const PRIMARY: u8 = 0x04;
    /// The program is in the secondary-space mode.
    pub const SECONDARY: u8 = 0x40;
}

/// `ADDFRR`: adds an entry to the stack of functional recovery routines. If the stack is full,
/// the instruction branches to a routine of the control program.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. `r1` contains the entry code, and receives the address of the work
///   area of the new entry. `r2` contains the address of the routine.
fn add_recovery_routine(cpu: &mut Cpu<S370>, op: Rre) -> Result<(), Trap> {
    /// The address of the word that contains the address of the stack header.
    const STACK: u64 = 0x380;
    /// The address of the word that contains the address of the routine for a full stack.
    const STACK_FULL: u64 = 0x3F4;
    /// The address of the byte that shows the secondary-space mode.
    const MODE: u64 = 0x49C;
    /// The address of the copy of control registers 3 and 4.
    const AUTHORITY: u64 = 0x5C4;
    /// The distance from the stack header to the copies of control registers 3 and 4. There is
    /// one copy for each entry, and its size is a quarter of the size of the entry.
    const AUTHORITY_TABLE: u64 = 120;

    cpu.require_supervisor()?;
    let at = |address: u64| Space::PRIMARY.at(address);
    let header = cpu.fetch::<u32>(at(STACK))?;
    let header = at(cpu.wrap(header.into()));
    let mut word = |distance| cpu.fetch::<u32>(cpu.after(header, distance)).map(u64::from);
    let [base, last, size, current] = [word(0)?, word(4)?, word(8)?, word(12)?];
    let entry = at(cpu.wrap(cpu.wrap(current) + size));
    if entry.address > cpu.wrap(last) {
        let routine: u32 = cpu.fetch(at(STACK_FULL))?;
        cpu.branch(routine.into());
        return Ok(());
    }

    let mut code: u8 = cpu.register(op.r1);
    let routine: u32 = cpu.register(op.r2);
    // The low bit shows that the entry has a code.
    cpu.store(entry, routine | u32::from(code != 0))?;
    if code & (entry_code::ALL_SPACES | entry_code::PRIMARY) != 0 {
        code |= cpu.fetch::<u8>(at(MODE))? & entry_code::SECONDARY;
        let distance = entry.address.wrapping_sub(cpu.wrap(base)) >> 2;
        let authority: u64 = cpu.fetch(at(AUTHORITY))?;
        cpu.store(cpu.after(header, distance + AUTHORITY_TABLE), authority)?;
    }
    if code != 0 {
        cpu.store(cpu.after(entry, 7), code)?;
    }
    cpu.store(cpu.after(header, 12), entry.address as u32)?;

    // Set the work area to zero.
    let area = cpu.after(entry, 8);
    let zeros = [0; 256];
    for start in (0..size).step_by(zeros.len()) {
        let length = (size - start).min(zeros.len() as u64);
        cpu.store_bytes(cpu.after(area, start), &zeros[..length as usize])?;
    }
    cpu.set_register(op.r1, area.address as u32);
    Ok(())
}
