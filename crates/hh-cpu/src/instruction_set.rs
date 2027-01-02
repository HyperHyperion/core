// SPDX-License-Identifier: QPL-1.0
// OPCODE.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) Copyright Roger Bowler, 2010-2011
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2013-2023
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from opcode.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The table that connects each operation code to its handler.

use std::collections::BTreeMap;
use std::fmt;
use std::ptr::NonNull;

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::feature::FeatureError;
use crate::format::{Format, Instruction};
use crate::interpretive::Guarded;
use crate::program::{ProgramCode, Trap};

/// The function that decodes and executes one instruction.
pub type Execute<A> = fn(&mut Cpu<A>, Instruction) -> Result<(), Trap>;

/// A function that executes an instruction after the decoder runs.
///
/// A handler must be a function, or a closure that captures nothing except such
/// functions. Then the compiler can put the handler into the decoder.
pub trait Handler<A: Arch, F: Format>:
    Fn(&mut Cpu<A>, F) -> Result<(), Trap> + Copy + 'static
{
}

impl<A, F, H> Handler<A, F> for H
where
    A: Arch,
    F: Format,
    H: Fn(&mut Cpu<A>, F) -> Result<(), Trap> + Copy + 'static,
{
}

/// An operation code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Opcode {
    /// Byte 0, for example `1A` for `AR`.
    One(u8),
    /// Bytes 0 and 1, for example `B222` for `IPM`.
    Two(u16),
    /// Byte 0 and the low four bits of byte 1. For example, `Nibble(0xA7, 0xC)`
    /// is `MHI`.
    Nibble(u8, u8),
    /// Bytes 0 and 5. For example, `Six(0xE3, 0x04)` is `LG`.
    Six(u8, u8),
}

impl fmt::Display for Opcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::One(first) => write!(f, "{first:02X}"),
            Self::Two(both) => write!(f, "{both:04X}"),
            Self::Nibble(first, low) => write!(f, "{first:02X}x{low:X}"),
            Self::Six(first, last) => write!(f, "{first:02X}..{last:02X}"),
        }
    }
}

impl Opcode {
    /// Returns the operation code to look for, from most to least specific.
    ///
    /// - `instruction`: the bytes of the instruction.
    fn candidates(instruction: Instruction) -> [Self; 4] {
        let (first, second) = (instruction.byte(0), instruction.byte(1));
        [
            Self::Six(first, instruction.byte(5)),
            Self::Two(instruction.halfword(0)),
            Self::Nibble(first, second & 15),
            Self::One(first),
        ]
    }
}

/// What the table knows about one operation code.
#[derive(Clone, Copy, Debug)]
struct Entry {
    mnemonic: &'static str,
    feature: &'static str,
}

/// The instructions of the features that are on.
///
/// All CPUs with the same architecture and features can share one set.
pub struct InstructionSet<A: Arch> {
    /// One element for each value of the first two bytes.
    first: Box<[Execute<A>; 0x1_0000]>,
    /// One table for each group in [`SIXTH_BYTE_GROUPS`]. The index in the table
    /// is byte 5.
    sixth: Box<[[Execute<A>; 0x100]; SIXTH_BYTE_GROUPS.len()]>,
    entries: BTreeMap<Opcode, Entry>,
    facilities: [u64; 4],
    /// The names of the features that are on.
    features: Vec<&'static str>,
    /// The function codes of each instruction that has them. There are only a few such
    /// instructions.
    functions: Vec<(Opcode, u128)>,
    /// The instructions for which the host of a virtual machine has a rule.
    guarded: BTreeMap<Opcode, Guarded<A>>,
}

impl<A: Arch> InstructionSet<A> {
    /// Makes a set without instructions.
    pub(crate) fn empty() -> Self {
        Installer::new().set
    }

    /// Returns the function that executes an instruction.
    ///
    /// - `instruction`: the bytes of the instruction.
    #[inline(always)]
    pub(crate) fn find(&self, instruction: Instruction) -> Execute<A> {
        self.first[usize::from(instruction.halfword(0))]
    }

    /// Returns the facility list that the guest sees. Facility 0 is the high bit
    /// of the first element.
    pub fn facilities(&self) -> &[u64; 4] {
        &self.facilities
    }

    /// Returns true if the facility list contains a facility.
    ///
    /// - `bit`: the number of the facility.
    pub fn has_facility(&self, bit: u16) -> bool {
        self.facilities[usize::from(bit / 64)] << (bit % 64) >> 63 != 0
    }

    /// Returns true if a feature is on.
    ///
    /// - `name`: the name of the feature.
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.contains(&name)
    }

    /// Returns the function codes of an instruction that the features supply. Function code
    /// 0 is the high bit. This is also the result of the query function.
    ///
    /// - `opcode`: the operation code.
    pub fn functions(&self, opcode: Opcode) -> u128 {
        let entry = self.functions.iter().find(|(instruction, _)| *instruction == opcode);
        entry.map_or(0, |&(_, functions)| functions)
    }

    /// Returns the mnemonic of an instruction and the name of its feature. It
    /// returns `None` if no feature that is on contains the instruction.
    ///
    /// - `instruction`: the bytes of the instruction.
    pub fn describe(&self, instruction: Instruction) -> Option<(&'static str, &'static str)> {
        let entry =
            Opcode::candidates(instruction).iter().find_map(|code| self.entries.get(code))?;
        Some((entry.mnemonic, entry.feature))
    }

    /// Returns true if a feature that is on contains an instruction.
    ///
    /// - `opcode`: the operation code.
    pub fn contains(&self, opcode: Opcode) -> bool {
        self.entries.contains_key(&opcode)
    }

    /// Returns the rule for an instruction of a virtual machine.
    ///
    /// - `instruction`: the bytes of the instruction. It must have a rule.
    pub(crate) fn guarded(&self, instruction: Instruction) -> Guarded<A> {
        *Opcode::candidates(instruction)
            .iter()
            .find_map(|code| self.guarded.get(code))
            .expect("only an instruction with a rule uses this function")
    }

    /// Replaces the function of each instruction that has a name.
    ///
    /// - `mnemonic`: the name.
    /// - `guard`: the new function.
    /// - `rule`: makes the data for the new function. Its parameter is the old function.
    pub(crate) fn guard(
        &mut self,
        mnemonic: &str,
        guard: Execute<A>,
        rule: impl Fn(Execute<A>) -> Guarded<A>,
    ) {
        let codes: Vec<Opcode> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.mnemonic == mnemonic)
            .map(|(&code, _)| code)
            .collect();
        for code in codes {
            self.guarded.insert(code, rule(self.function_of(code)));
            self.place(code, guard);
        }
    }

    /// Writes a function into the table.
    ///
    /// - `opcode`: the operation code.
    /// - `execute`: the function.
    fn place(&mut self, opcode: Opcode, execute: Execute<A>) {
        let first = &mut self.first;
        match opcode {
            Opcode::One(byte) => first[usize::from(byte) << 8..][..0x100].fill(execute),
            Opcode::Two(both) => first[usize::from(both)] = execute,
            Opcode::Nibble(byte, low) => {
                for high in 0..16 {
                    first[usize::from(byte) << 8 | high << 4 | usize::from(low)] = execute;
                }
            }
            Opcode::Six(byte, last) => {
                self.sixth[sixth_byte_group(byte)][usize::from(last)] = execute;
            }
        }
    }

    /// Returns the function in the table for an operation code.
    ///
    /// - `opcode`: the operation code.
    fn function_of(&self, opcode: Opcode) -> Execute<A> {
        match opcode {
            Opcode::One(byte) => self.first[usize::from(byte) << 8],
            Opcode::Two(both) => self.first[usize::from(both)],
            Opcode::Nibble(byte, low) => self.first[usize::from(byte) << 8 | usize::from(low)],
            Opcode::Six(byte, last) => self.sixth[sixth_byte_group(byte)][usize::from(last)],
        }
    }

    /// Returns each operation code with its mnemonic and the name of its feature.
    pub fn instructions(&self) -> impl Iterator<Item = (Opcode, &'static str, &'static str)> {
        self.entries.iter().map(|(&code, entry)| (code, entry.mnemonic, entry.feature))
    }
}

impl<A: Arch> fmt::Debug for InstructionSet<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstructionSet")
            .field("architecture", &A::NAME)
            .field("instructions", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// Puts the instructions of one feature after another into an [`InstructionSet`].
pub struct Installer<A: Arch> {
    set: InstructionSet<A>,
    feature: &'static str,
    conflict: Option<FeatureError>,
}

impl<A: Arch> Installer<A> {
    /// Makes an installer with no instructions. Each operation code then causes
    /// an operation exception.
    pub(crate) fn new() -> Self {
        let mut first = vec![not_installed as Execute<A>; 0x1_0000];
        let groups: [Execute<A>; SIXTH_BYTE_GROUPS.len()] = [
            find_by_sixth_byte::<A, 0>,
            find_by_sixth_byte::<A, 1>,
            find_by_sixth_byte::<A, 2>,
            find_by_sixth_byte::<A, 3>,
            find_by_sixth_byte::<A, 4>,
            find_by_sixth_byte::<A, 5>,
        ];
        for (byte, find) in SIXTH_BYTE_GROUPS.into_iter().zip(groups) {
            first[usize::from(byte) << 8..][..0x100].fill(find);
        }
        Self {
            set: InstructionSet {
                first: first.try_into().unwrap_or_else(|_| unreachable!("the size is the same")),
                sixth: Box::new([[not_installed; 0x100]; SIXTH_BYTE_GROUPS.len()]),
                entries: BTreeMap::new(),
                facilities: [0; 4],
                features: Vec::new(),
                functions: Vec::new(),
                guarded: BTreeMap::new(),
            },
            feature: "",
            conflict: None,
        }
    }

    /// Starts the next feature.
    ///
    /// - `feature`: the name of the feature.
    /// - `facilities`: the facility bits that the feature reports.
    pub(crate) fn begin(&mut self, feature: &'static str, facilities: &[u16]) {
        self.feature = feature;
        self.set.features.push(feature);
        for &bit in facilities {
            self.set.facilities[usize::from(bit / 64)] |= 1 << (63 - bit % 64);
        }
    }

    /// Returns the instruction set, or the first conflict between two features.
    pub(crate) fn finish(self) -> Result<InstructionSet<A>, FeatureError> {
        self.conflict.map_or(Ok(self.set), Err)
    }

    /// Adds one instruction.
    ///
    /// - `opcode`: the operation code.
    /// - `mnemonic`: the name in the assembler language.
    /// - `_handler`: the function that executes the instruction. Its second
    ///   parameter selects the instruction format.
    pub fn add<F: Format, H: Handler<A, F>>(
        &mut self,
        opcode: Opcode,
        mnemonic: &'static str,
        _handler: H,
    ) {
        let entry = Entry { mnemonic, feature: self.feature };
        if let Some(other) = self.set.entries.insert(opcode, entry) {
            self.conflict.get_or_insert(FeatureError::Conflict {
                opcode,
                features: [other.feature, self.feature],
            });
        }
        self.set.place(opcode, decode_and_execute::<A, F, H>);
    }

    /// Adds functions to an instruction that a function code in a register controls. The
    /// instruction and its functions can be in different features.
    ///
    /// - `opcode`: the operation code.
    /// - `codes`: the function codes: 0 to 127.
    pub fn add_functions(&mut self, opcode: Opcode, codes: &[u8]) {
        let bits = codes.iter().fold(0, |bits, code| bits | 1 << (127 - code));
        let functions = &mut self.set.functions;
        match functions.iter_mut().find(|(instruction, _)| *instruction == opcode) {
            Some((_, installed)) => *installed |= bits,
            None => functions.push((opcode, bits)),
        }
    }
}

/// The values of byte 0 for which byte 5 completes the operation code.
const SIXTH_BYTE_GROUPS: [u8; 6] = [0xE3, 0xE6, 0xE7, 0xEB, 0xEC, 0xED];

/// Returns the index in [`SIXTH_BYTE_GROUPS`].
///
/// - `byte`: the value of byte 0.
fn sixth_byte_group(byte: u8) -> usize {
    let position = SIXTH_BYTE_GROUPS.iter().position(|group| *group == byte);
    position.expect("SIXTH_BYTE_GROUPS contains each group")
}

/// Causes an operation exception, because no feature contains the instruction.
///
/// - `_cpu`: the CPU that executes the instruction.
/// - `_instruction`: the bytes of the instruction.
fn not_installed<A: Arch>(_cpu: &mut Cpu<A>, _instruction: Instruction) -> Result<(), Trap> {
    Err(ProgramCode::OPERATION.into())
}

/// Uses byte 5 to find the function for an instruction, and calls it.
///
/// - `GROUP`: the index in [`SIXTH_BYTE_GROUPS`].
/// - `cpu`: the CPU that executes the instruction.
/// - `instruction`: the bytes of the instruction.
fn find_by_sixth_byte<A: Arch, const GROUP: usize>(
    cpu: &mut Cpu<A>,
    instruction: Instruction,
) -> Result<(), Trap> {
    let execute = cpu.instructions().sixth[GROUP][usize::from(instruction.byte(5))];
    execute(cpu, instruction)
}

/// Decodes an instruction and calls its handler.
///
/// The table holds this function, and not the handler. Each `H` makes a separate
/// copy, in which the compiler can put the decoder and the handler together.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `instruction`: the bytes of the instruction.
fn decode_and_execute<A: Arch, F: Format, H: Handler<A, F>>(
    cpu: &mut Cpu<A>,
    instruction: Instruction,
) -> Result<(), Trap> {
    // A table element is a plain function pointer. Thus it cannot hold a handler
    // that contains data. This check is at compile time.
    const { assert!(size_of::<H>() == 0, "a handler must not capture data") };
    // SAFETY: `H` has no bytes, so a read from an aligned pointer that is not null
    // is valid. `Installer::add` received a value of `H`, so the type has a value,
    // and `H` is `Copy`, so a second value of it is permitted.
    let handler = unsafe { NonNull::<H>::dangling().read() };
    handler(cpu, F::decode(instruction))
}
