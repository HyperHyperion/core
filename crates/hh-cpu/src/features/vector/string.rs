// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Instructions that examine and search strings.

use super::C;
use crate::format::{Register, VectorRegister, VrrA, VrrB, VrrD};
use crate::program::Trap;
use crate::vector::{Element, Vector, VectorInstaller, require, with_element};

/// The options in the last mask of an instruction.
#[derive(Clone, Copy)]
struct Options(u8);

impl Options {
    /// Makes the options.
    ///
    /// - `mask`: the mask.
    #[inline(always)]
    const fn new(mask: Register) -> Self {
        Self(mask.number())
    }

    /// Returns true if the program wants the elements that do not match.
    #[inline(always)]
    const fn inverts(self) -> bool {
        self.0 & 8 != 0
    }

    /// Returns true if the result is a vector of masks, and false if it is a byte number.
    #[inline(always)]
    const fn wants_masks(self) -> bool {
        self.0 & 4 != 0
    }

    /// Returns true if the program also looks for an element that is zero.
    #[inline(always)]
    const fn finds_zero(self) -> bool {
        self.0 & 2 != 0
    }

    /// Returns true if the instruction sets the condition code.
    #[inline(always)]
    const fn sets_condition(self) -> bool {
        self.0 & 1 != 0
    }

    /// Returns a vector with ones in each element that is zero, if the program looks for
    /// such an element.
    ///
    /// - `E`: the type of the elements.
    /// - `source`: the vector to examine.
    #[inline(always)]
    fn zeros<E: Element>(self, source: Vector) -> Vector {
        if self.finds_zero() {
            source.map::<E>(|element| E::mask(element == E::default()))
        } else {
            Vector::default()
        }
    }
}

/// Adds the instructions of the vector facility.
///
/// - `set`: receives the instructions.
pub fn install(set: &mut VectorInstaller<'_>) {
    set.add(0xE75C, "VISTR", |cpu: &mut C, op: VrrA| {
        let source = cpu.vector(op.v2);
        let zeros = with_element!(cpu, op.m3.number(), [u8 u16 u32], E => {
            source.map::<E>(|element| E::mask(element == 0))
        });
        // The bits before the first zero element.
        let length = 8 * zeros.first_byte_with_ones();
        let string = !u128::MAX.checked_shr(length).unwrap_or(0);
        cpu.set_vector(op.v1, Vector::from_bits(source.bits() & string));
        if Options::new(op.m5).sets_condition() {
            cpu.psw.condition = if length == u128::BITS { 3 } else { 0 };
        }
        Ok(())
    });
    set.add(0xE780, "VFEE", |cpu: &mut C, op: VrrB| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let options = Options::new(op.m5);
        let [equal, zeros] = with_element!(cpu, op.m4.number(), [u8 u16 u32], E => {
            [a.zip::<E>(b, |a, b| E::mask(a == b)), options.zeros::<E>(a)]
        });
        require(op.m5.number() < 4)?;
        finish_search(cpu, op.v1, options, equal, zeros);
        Ok(())
    });
    set.add(0xE781, "VFENE", find_not_equal);
    set.add(0xE782, "VFAE", |cpu: &mut C, op: VrrB| {
        let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
        let options = Options::new(op.m5);
        let [equal, zeros] = with_element!(cpu, op.m4.number(), [u8 u16 u32], E => {
            [equal_to_any::<E>(a, b), options.zeros::<E>(a)]
        });
        finish_search(cpu, op.v1, options, equal, zeros);
        Ok(())
    });
    set.add(0xE78A, "VSTRC", |cpu: &mut C, op: VrrD| {
        let [a, limits, controls] = [op.v2, op.v3, op.v4].map(|register| cpu.vector(register));
        let options = Options::new(op.m6);
        let [inside, zeros] = with_element!(cpu, op.m5.number(), [u8 u16 u32], E => {
            [in_any_range::<E>(a, limits, controls), options.zeros::<E>(a)]
        });
        finish_search(cpu, op.v1, options, inside, zeros);
        Ok(())
    });
}

/// Adds the instructions of the second vector-enhancements facility.
///
/// - `set`: receives the instructions.
pub fn install_enhancements_2(set: &mut VectorInstaller<'_>) {
    set.add(0xE78B, "VSTRS", search_string);
}

/// Writes the result of a search, and sets the condition code if the program requests it.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `target`: the register for the result.
/// - `options`: the options in the instruction.
/// - `found`: a vector with ones in each element that matches.
/// - `zeros`: a vector with ones in each element that ends the string.
#[inline(always)]
fn finish_search(
    cpu: &mut C,
    target: VectorRegister,
    options: Options,
    found: Vector,
    zeros: Vector,
) {
    let found = if options.inverts() { found.map::<u64>(|bits| !bits) } else { found };
    let [first, end] = [found, zeros].map(Vector::first_byte_with_ones);
    let result = if options.wants_masks() { found } else { byte_number(first.min(end)) };
    cpu.set_vector(target, result);
    if options.sets_condition() {
        cpu.psw.condition = match (first, end) {
            (16, 16) => 3,
            (_, 16) => 1,
            _ if first < end => 2,
            _ => 0,
        };
    }
}

/// Makes the vector for a byte number. The number is in byte 7.
///
/// - `number`: the byte number.
#[inline(always)]
fn byte_number(number: u32) -> Vector {
    Vector::default().with_element(0, u64::from(number))
}

/// `VFENE`: finds the first element that is not the same in two vectors.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn find_not_equal(cpu: &mut C, op: VrrB) -> Result<(), Trap> {
    let [a, b] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    let options = Options::new(op.m5);
    let [different, zeros] = with_element!(cpu, op.m4.number(), [u8 u16 u32], E => {
        [a.zip::<E>(b, |a, b| E::mask(a != b)), options.zeros::<E>(a)]
    });
    require(op.m5.number() < 4)?;
    let [first, end] = [different, zeros].map(Vector::first_byte_with_ones);
    cpu.set_vector(op.v1, byte_number(first.min(end)));
    if options.sets_condition() {
        cpu.psw.condition = match (first, end) {
            (16, 16) => 3,
            _ if end < first => 0,
            // The bits on the left of the first difference are equal.
            _ if a.bits() < b.bits() => 1,
            _ => 2,
        };
    }
    Ok(())
}

/// Returns a vector with ones in each element of `a` that is equal to an element of `b`.
///
/// - `E`: the type of the elements.
/// - `a`, `b`: the vectors.
#[inline(always)]
fn equal_to_any<E: Element>(a: Vector, b: Vector) -> Vector {
    (0..E::COUNT).fold(Vector::default(), |found, index| {
        let value: E = b.element(index);
        found.zip::<E>(a, |found, a| found | E::mask(a == value))
    })
}

/// Returns a vector with ones in each element that is in one of the ranges.
///
/// - `E`: the type of the elements.
/// - `a`: the elements to examine.
/// - `limits`: two limits for each range.
/// - `controls`: one element for each limit. Its three high bits tell if an element that is
///   equal to, less than or greater than the limit passes the test.
#[inline(always)]
fn in_any_range<E: Element>(a: Vector, limits: Vector, controls: Vector) -> Vector {
    (0..E::COUNT).step_by(2).fold(Vector::default(), |found, pair| {
        let inside = [pair, pair + 1].map(|index| {
            let limit: E = limits.element(index);
            let control: E = controls.element(index);
            let [equal, less, greater] = [1, 2, 3]
                .map(|bit| E::mask(control >> (E::BITS - bit) & E::flag(true) != E::default()));
            a.map::<E>(|a| {
                E::mask(a == limit) & equal
                    | E::mask(a < limit) & less
                    | E::mask(a > limit) & greater
            })
        });
        found.zip3::<E>(inside[0], inside[1], |found, first, second| found | first & second)
    })
}

/// `VSTRS`: finds a short string in a vector. The string can continue after the end of the
/// vector.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands. Byte 7 of the fourth operand is the length of the short string.
fn search_string(cpu: &mut C, op: VrrD) -> Result<(), Trap> {
    let [text, pattern] = [cpu.vector(op.v2), cpu.vector(op.v3)];
    let length = cpu.vector(op.v4).element::<u8>(7).into();
    let options = Options::new(op.m6);
    let (place, condition) = with_element!(cpu, op.m5.number(), [u8 u16 u32], E => {
        find_string::<E>(text, pattern, length, options)
    });
    require(op.m6.number() & !2 == 0)?;
    cpu.set_vector(op.v1, byte_number(place));
    cpu.psw.condition = condition;
    Ok(())
}

/// Finds a short string. It returns the number of its first byte or 16, and the condition
/// code.
///
/// - `E`: the type of the elements.
/// - `text`: the vector to examine.
/// - `pattern`: the short string, on the left.
/// - `length`: the number of bytes in the short string.
/// - `options`: the options in the instruction.
fn find_string<E: Element>(
    text: Vector,
    pattern: Vector,
    mut length: u32,
    options: Options,
) -> (u32, u8) {
    // A zero element ends the text and the short string, if the program requests it.
    let [end, pattern_end] =
        [text, pattern].map(|vector| options.zeros::<E>(vector).first_byte_with_ones());
    if options.finds_zero() {
        length = length.min(pattern_end);
    }
    if length == 0 {
        return (0, 2);
    }
    // The architecture does not tell what occurs if the length is not a multiple of the
    // element size, or is more than 16. This is the behavior of a z15.
    if !length.is_multiple_of(E::BITS / 8) {
        return (16, 0);
    }
    length = length.min(16);

    // Only an element that is equal to the first element of the string can be its start.
    let first: E = pattern.element(0);
    let mut starts = text.map::<E>(|element| E::mask(element == first));
    let pattern_mask = u128::MAX << (128 - 8 * length);
    loop {
        let start = starts.first_byte_with_ones();
        if start >= end {
            return (16, u8::from(end < 16));
        }
        // The text moves to the left, so its last bytes are not valid.
        let mask = pattern_mask & u128::MAX << (8 * start);
        if (text.bits() << (8 * start) ^ pattern.bits()) & mask == 0 {
            if start + length <= end {
                return (start, 2);
            }
            // A string that ends in this vector cannot continue in the next one.
            if end == 16 {
                return (start, 3);
            }
        }
        starts = starts.with_element(start as usize / size_of::<E>(), E::default());
    }
}
