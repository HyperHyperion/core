// SPDX-License-Identifier: QPL-1.0
// NNPA.C       (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from nnpa.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The neural-network-processing-assist facility. It has instructions that convert numbers to
//! and from NNP-data-type 1. The CPU does not do calculations with tensors. A program can ask
//! for the functions that the CPU has.
//!
//! An NNP number has 16 bits: a sign, an exponent with 6 bits and a bias of 31, and a fraction
//! with 9 bits. If all bits after the sign are ones, the number is a NaN or infinity. If they
//! are all zeros, the number is zero. There are no subnormal numbers.

use super::float::at_element;
use super::{C, Sources};
use crate::arch::ZArch;
use crate::feature::Feature;
use crate::float::FloatException::{self, Inexact, Invalid, Overflow, Underflow};
use crate::format::{Register, Rre, VectorRegister, VrrA, VrrC};
use crate::instruction_set::{Installer, Opcode};
use crate::program::Trap;
use crate::vector::{Element, Vector, VectorInstaller};

/// The magnitude of an NNP number that is a NaN or infinity.
const NNP_NAN: u32 = 0x7FFF;
/// The number of bits in the fraction of an NNP number.
const NNP_FRACTION: u32 = 9;
/// The number of bits in the fraction of a short number.
const SHORT_FRACTION: u32 = 23;
/// The number of bits in the fraction of a tiny number.
const TINY_FRACTION: u32 = 10;
/// The magnitude of infinity in the short format. A NaN has a larger magnitude.
const SHORT_INFINITY: u32 = 0x7F80_0000;
/// The magnitude of infinity in the tiny format.
const TINY_INFINITY: u32 = 0x7C00;
/// The bias of the exponent in an NNP number.
const NNP_BIAS: u32 = 31;
/// The bias of the exponent in a tiny number.
const TINY_BIAS: u32 = 15;
/// The bias of the exponent in a short number.
const SHORT_BIAS: u32 = 127;
/// The bits, without the last ones, of the short number that has the same exponent as the bits
/// of zero in NNP.
const SHORT_ZERO: u32 = (SHORT_BIAS - NNP_BIAS) << NNP_FRACTION;
/// The bits of the NNP number that has the same exponent as the bits of zero in the tiny
/// format.
const TINY_ZERO: u16 = ((NNP_BIAS - TINY_BIAS) << NNP_FRACTION) as u16;

/// A mask that selects NNP-data-type 1.
const NNP: u8 = 0;
/// A mask that selects the tiny format.
const TINY: u8 = 1;
/// A mask that selects the short format.
const SHORT: u8 = 2;

/// The neural-network-processing-assist facility.
#[derive(Clone, Copy, Debug)]
pub struct NeuralNetworkAssist;

impl Feature<ZArch> for NeuralNetworkAssist {
    fn name(&self) -> &'static str {
        "neural-network-assist"
    }

    fn facilities(&self) -> &'static [u16] {
        &[165]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["vector"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        set.add(Opcode::Two(0xB93B), "NNPA", process);
        let set = &mut VectorInstaller(set);
        set.add(0xE655, "VCNF", |cpu: &mut C, op: VrrA| {
            let source = cpu.vector(op.v2);
            if !has_types(cpu, [op.m3, op.m4], [NNP, TINY])? {
                return Ok(());
            }
            convert(
                cpu,
                op.v1,
                |part| source.map(|number| ordinary_tiny_to_nnp(number)[part]),
                |part| source.map(|number| tiny_to_nnp(number)[part]),
            )
        });
        set.add(0xE65D, "VCFN", |cpu: &mut C, op: VrrA| {
            let source = cpu.vector(op.v2);
            if !has_types(cpu, [op.m3, op.m4], [TINY, NNP])? {
                return Ok(());
            }
            convert(
                cpu,
                op.v1,
                |part| source.map(|number| ordinary_nnp_to_tiny(number)[part]),
                |part| source.map(|number| nnp_to_tiny(number)[part]),
            )
        });
        set.add(0xE656, "VCLFNH", lengthen::<false>);
        set.add(0xE65E, "VCLFNL", lengthen::<true>);
        set.add(0xE675, "VCRNF", |cpu: &mut C, op: VrrC| {
            let [high, low] = op.sources(cpu);
            if !has_types(cpu, [op.m4, op.m5], [NNP, SHORT])? {
                return Ok(());
            }
            convert(
                cpu,
                op.v1,
                |part| high.pack(low, |number| ordinary_short_to_nnp(number)[part]),
                |part| high.pack(low, |number| short_to_nnp(number)[part]),
            )
        });
    }
}

/// `VCLFNH`, `VCLFNL`: converts half of the elements from NNP to short.
///
/// - `LOW`: true for the right half, and false for the left half.
/// - `cpu`: the CPU that executes the instruction.
/// - `op`: the operands.
fn lengthen<const LOW: bool>(cpu: &mut C, op: VrrA) -> Result<(), Trap> {
    if !has_types(cpu, [op.m3, op.m4], [SHORT, NNP])? {
        return Ok(());
    }
    let source = cpu.vector(op.v2).unpack::<u16, LOW>();
    let first = if LOW { u32::COUNT } else { 0 };
    complete::<u32>(cpu, op.v1, first, |part| source.map(|number| nnp_to_short(number)[part]))
}

/// `NNPA`: does the function that general register 0 selects. The CPU has only the function
/// that stores a list of the functions.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `_op`: the operands. The CPU ignores them.
fn process(cpu: &mut C, _op: Rre) -> Result<(), Trap> {
    const QUERY: u8 = 0;
    const NOT_INSTALLED: u64 = 2;
    let function: u32 = cpu.register(Register::new(0));
    let target = cpu.register_operand(Register::new(1));
    cpu.require_alignment(target.address, 8)?;
    if function as u8 != QUERY {
        let status: u64 = cpu.register(Register::new(0));
        cpu.set_register(Register::new(0), status << 16 >> 16 | NOT_INSTALLED << 48);
        cpu.psw.condition = 1;
        return Ok(());
    }
    let mut block = [0; 256];
    // The bit for each function: only the query.
    block[0] = 0x80;
    // The bit for each data type: only NNP-data-type 1.
    block[48] = 0x80;
    // The bit for each format that the CPU can convert: tiny and short.
    block[72] = 0x80 >> TINY | 0x80 >> SHORT;
    cpu.store_bytes(target, &block)?;
    cpu.psw.condition = 0;
    Ok(())
}

/// Examines the two masks that select the data types. Returns true if the CPU has this
/// conversion. If it does not, an inexact exception tells the program. Without an
/// interruption, the result is not predictable, and the instruction changes no register.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `masks`: the masks.
/// - `supported`: the data types that the instruction can convert.
#[inline(always)]
fn has_types(cpu: &mut C, masks: [Register; 2], supported: [u8; 2]) -> Result<bool, Trap> {
    let is_supported = masks.map(Register::number) == supported;
    if !is_supported {
        cpu.float_control.signal(Inexact).map_err(|trap| at_element(trap, 0))?;
    }
    Ok(is_supported)
}

/// The two parts of a converted element: its bits, and the code of its exception. The code is
/// zero if there is no exception.
type Converted<E> = [E; 2];

/// Converts 8 elements and writes them to a register. Almost all numbers are ordinary. Thus
/// the function first tries a conversion that the host does on all elements at the same time.
///
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `ordinary`: converts all elements, and returns one part of each result. The parts are
///   the bits, and a number that is zero if this function can convert the element.
/// - `exact`: see `convert` in [`complete`].
#[inline(always)]
fn convert(
    cpu: &mut C,
    register: VectorRegister,
    ordinary: impl Fn(usize) -> Vector,
    exact: impl Fn(usize) -> Vector,
) -> Result<(), Trap> {
    if ordinary(1).bits() != 0 {
        return complete::<u16>(cpu, register, 0, exact);
    }
    cpu.set_vector(register, ordinary(0));
    Ok(())
}

/// Writes converted elements to a register, and signals their exceptions. If an exception
/// causes an interruption, nothing changes.
///
/// - `E`: the type of the elements.
/// - `cpu`: the CPU that executes the instruction.
/// - `register`: the register.
/// - `first`: the number of the first source element.
/// - `convert`: converts all elements, and returns one part of each [`Converted`]. The
///   parameter is the number of the part.
#[inline(always)]
fn complete<E: Element + Into<u128>>(
    cpu: &mut C,
    register: VectorRegister,
    first: usize,
    convert: impl Fn(usize) -> Vector,
) -> Result<(), Trap> {
    let exceptions = convert(1);
    // Most numbers do not have an exception.
    if exceptions.bits() != 0 {
        let mut control = cpu.float_control;
        for index in 0..E::COUNT {
            let code = exceptions.element::<E>(index).into();
            let exception =
                [Invalid, Overflow, Underflow].into_iter().find(|&known| known as u128 == code);
            if let Some(exception) = exception {
                control.signal(exception).map_err(|trap| at_element(trap, first + index))?;
            }
        }
        cpu.float_control = control;
    }
    cpu.set_vector(register, convert(0));
    Ok(())
}

/// Adds the sign to the result of a quick conversion.
///
/// - `sign`: the number with the sign in bit 0.
/// - `is_zero`: true if the number is zero.
/// - `magnitude`: the bits of the result without the sign, if the number is not zero.
/// - `is_ordinary`: true if `magnitude` is correct.
#[inline(always)]
const fn ordinary(sign: u16, is_zero: bool, magnitude: u16, is_ordinary: bool) -> [u16; 2] {
    let magnitude = if is_zero { 0 } else { magnitude };
    [sign & 0x8000 | magnitude, !(is_zero | is_ordinary) as u16]
}

/// Does the function of [`short_to_nnp`] for numbers without an exception.
///
/// - `bits`: the number.
#[inline(always)]
const fn ordinary_short_to_nnp(bits: u32) -> [u16; 2] {
    let magnitude = bits & 0x7FFF_FFFF;
    let result = round_short(magnitude).wrapping_sub(SHORT_ZERO);
    let is_ordinary = result.wrapping_sub(1) < NNP_NAN - 1;
    ordinary((bits >> 16) as u16, magnitude == 0, result as u16, is_ordinary)
}

/// Does the function of [`tiny_to_nnp`] for numbers that are normal or zero.
///
/// - `bits`: the number.
#[inline(always)]
const fn ordinary_tiny_to_nnp(bits: u16) -> [u16; 2] {
    const SMALLEST: u16 = 1 << TINY_FRACTION;
    let magnitude = bits & 0x7FFF;
    let result = ((magnitude + 1) >> 1) + TINY_ZERO;
    let is_ordinary = magnitude.wrapping_sub(SMALLEST) < TINY_INFINITY as u16 - SMALLEST;
    ordinary(bits, magnitude == 0, result, is_ordinary)
}

/// Does the function of [`nnp_to_tiny`] if the result is a normal number or zero.
///
/// - `bits`: the number.
#[inline(always)]
const fn ordinary_nnp_to_tiny(bits: u16) -> [u16; 2] {
    const SMALLEST: u16 = 1 << NNP_FRACTION;
    let magnitude = bits & 0x7FFF;
    let result = magnitude.wrapping_sub(TINY_ZERO);
    let is_ordinary = result.wrapping_sub(SMALLEST) < (TINY_INFINITY >> 1) as u16 - SMALLEST;
    ordinary(bits, magnitude == 0, result << 1, is_ordinary)
}

/// Returns the code of an exception, or zero.
///
/// - `condition`: true if there is an exception.
/// - `exception`: the exception.
#[inline(always)]
const fn code_if(condition: bool, exception: FloatException) -> u32 {
    if condition { exception as u32 } else { 0 }
}

/// Changes the 32-bit parts of a converted element into 16-bit parts, and adds the sign.
///
/// - `sign`: the number with the sign in bit 0.
/// - `magnitude`: the bits of the result without the sign.
/// - `exception`: the code of the exception.
#[inline(always)]
const fn with_sign(sign: u16, magnitude: u32, exception: u32) -> Converted<u16> {
    [sign & 0x8000 | magnitude as u16, exception as u16]
}

/// Makes the fraction of a short number as short as the fraction of an NNP number, and rounds
/// it.
///
/// - `magnitude`: the number without the sign.
#[inline(always)]
const fn round_short(magnitude: u32) -> u32 {
    const LOST: u32 = SHORT_FRACTION - NNP_FRACTION;
    (magnitude + (1 << (LOST - 1))) >> LOST
}

/// Converts a short number to NNP, and rounds it to the nearest number. If two numbers are
/// equally near, the result is the one with the larger magnitude.
///
/// - `bits`: the number.
#[inline(always)]
fn short_to_nnp(bits: u32) -> Converted<u16> {
    let magnitude = bits & 0x7FFF_FFFF;
    let rounded = round_short(magnitude);
    let is_number = magnitude < SHORT_INFINITY;
    // NNP does not have the magnitude 2^-31, because its bits are the bits of zero.
    let is_small = rounded <= SHORT_ZERO;
    let is_large = rounded >= SHORT_ZERO + NNP_NAN;
    let result = match (is_number, is_small, is_large) {
        (false, ..) => NNP_NAN,
        (_, true, _) => 0,
        (.., true) => NNP_NAN - 1,
        _ => rounded - SHORT_ZERO,
    };
    let exception =
        code_if(is_small && magnitude != 0, Underflow) | code_if(is_large && is_number, Overflow);
    with_sign((bits >> 16) as u16, result, exception)
}

/// Converts a tiny number to NNP. NNP has all numbers of the tiny format, but the fraction has
/// one bit less.
///
/// - `bits`: the number.
#[inline(always)]
fn tiny_to_nnp(bits: u16) -> Converted<u16> {
    const LENGTHENED: u32 = SHORT_FRACTION - TINY_FRACTION;
    /// The value of the last bit of a subnormal number.
    const LAST_BIT: f32 = 1.0 / (1 << 24) as f32;
    let magnitude = u32::from(bits) & 0x7FFF;
    let short = if magnitude < 1 << TINY_FRACTION {
        (magnitude as f32 * LAST_BIT).to_bits()
    } else if magnitude < TINY_INFINITY {
        (magnitude << LENGTHENED) + ((SHORT_BIAS - TINY_BIAS) << SHORT_FRACTION)
    } else {
        SHORT_INFINITY
    };
    let [result, exception] = short_to_nnp(short);
    [bits & 0x8000 | result, exception]
}

/// Converts an NNP number to short. The result is always exact.
///
/// - `bits`: the number. The left half is zero.
#[inline(always)]
fn nnp_to_short(bits: u32) -> Converted<u32> {
    const QUIET_NAN: u32 = SHORT_INFINITY | 1 << (SHORT_FRACTION - 1);
    let magnitude = bits & NNP_NAN;
    let is_nan = magnitude == NNP_NAN;
    let result = if magnitude == 0 {
        0
    } else if is_nan {
        QUIET_NAN
    } else {
        (magnitude << (SHORT_FRACTION - NNP_FRACTION)) + ((SHORT_BIAS - NNP_BIAS) << SHORT_FRACTION)
    };
    [(bits & 0x8000) << 16 | result, code_if(is_nan, Invalid)]
}

/// Converts an NNP number to tiny, and rounds it to the nearest number. If two numbers are
/// equally near, the result is the one with the larger magnitude.
///
/// - `bits`: the number.
#[inline(always)]
fn nnp_to_tiny(bits: u16) -> Converted<u16> {
    const QUIET_NAN: u32 = TINY_INFINITY | 1 << (TINY_FRACTION - 1);
    /// The exponent, with its bias, of the largest subnormal numbers.
    const SUBNORMAL: u32 = NNP_BIAS - TINY_BIAS;
    /// The magnitude of the first number that is too large.
    const LIMIT: u32 = (SUBNORMAL + 31) << NNP_FRACTION;
    let magnitude = u32::from(bits) & 0x7FFF;
    let exponent = magnitude >> NNP_FRACTION;
    // The magnitude of a subnormal result is a number of bits with the value 2^-24.
    let significand = magnitude & 0x1FF | 1 << NNP_FRACTION;
    let shift = SUBNORMAL.saturating_sub(exponent);
    let rounded = (significand + (1 << shift >> 1)) >> shift;
    let is_exact = rounded << shift == significand;

    let (result, exception) = if magnitude == 0 {
        (0, 0)
    } else if magnitude == NNP_NAN {
        (QUIET_NAN, Invalid as u32)
    } else if magnitude >= LIMIT {
        (TINY_INFINITY, Overflow as u32)
    } else if exponent > SUBNORMAL {
        ((magnitude - (SUBNORMAL << NNP_FRACTION)) << (TINY_FRACTION - NNP_FRACTION), 0)
    } else {
        (rounded, code_if(!is_exact, Underflow))
    };
    with_sign(bits, result, exception)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the value of an NNP number that is not a NaN.
    ///
    /// - `bits`: the number.
    fn value(bits: u16) -> f64 {
        f32::from_bits(nnp_to_short(bits.into())[0]).into()
    }

    #[test]
    fn all_nnp_numbers_stay_the_same_in_the_short_format() {
        for bits in 0..=u16::MAX {
            let [short, exception] = nnp_to_short(bits.into());
            let is_nan = bits & 0x7FFF == 0x7FFF;
            assert_eq!(exception == 0x80, is_nan);
            assert_eq!(f32::from_bits(short).is_nan(), is_nan);
            assert_eq!(short_to_nnp(short), [bits, 0]);
        }
    }

    #[test]
    fn a_short_number_changes_into_the_nearest_nnp_number() {
        // Examine numbers near each NNP number, and near the middle between two of them.
        for bits in 1..0x7FFE_u16 {
            let [short, next] = [bits, bits + 1].map(|bits| nnp_to_short(bits.into())[0]);
            let middle = short.midpoint(next);
            assert_eq!(short_to_nnp(middle - 1), [bits, 0]);
            assert_eq!(short_to_nnp(middle), [bits + 1, 0]);
        }
        // The smallest and the largest numbers.
        assert_eq!(short_to_nnp(0x8000_0001), [0x8000, 0x10]);
        assert_eq!(short_to_nnp(0x3000_0000), [0, 0x10]);
        assert_eq!(short_to_nnp(0x3000_2000), [1, 0]);
        assert_eq!(short_to_nnp(0x4FFF_9FFF), [0x7FFE, 0]);
        assert_eq!(short_to_nnp(0xCFFF_A000), [0xFFFE, 0x20]);
        assert_eq!(short_to_nnp(0x7F7F_FFFF), [0x7FFE, 0x20]);
        assert_eq!(short_to_nnp(0x7F80_0000), [0x7FFF, 0]);
    }

    #[test]
    fn tiny_numbers_change_into_nnp_numbers() {
        assert_eq!(tiny_to_nnp(0x3C00), [0x3E00, 0]);
        assert_eq!(tiny_to_nnp(0xBC01), [0xBE01, 0]);
        // The smallest and the largest subnormal number.
        assert_eq!(value(tiny_to_nnp(0x0001)[0]), 2_f64.powi(-24));
        assert_eq!(value(tiny_to_nnp(0x03FF)[0]), 1023.0 * 2_f64.powi(-24));
        assert_eq!(tiny_to_nnp(0x8000), [0x8000, 0]);
        assert_eq!(tiny_to_nnp(0xFC00), [0xFFFF, 0]);
    }

    #[test]
    fn the_quick_conversions_give_the_same_results() {
        let check = |[quick, other]: [u16; 2], exact: Converted<u16>| {
            assert!(other != 0 || [quick, 0] == exact, "{quick:X} {exact:X?}");
            usize::from(other == 0)
        };
        // All numbers are ordinary, except subnormal, small, and large numbers.
        let [mut tiny, mut nnp] = [0; 2];
        for bits in 0..=u16::MAX {
            tiny += check(ordinary_tiny_to_nnp(bits), tiny_to_nnp(bits));
            nnp += check(ordinary_nnp_to_tiny(bits), nnp_to_tiny(bits));
        }
        assert_eq!([tiny, nnp], [2 * (30 * 1024 + 1), 2 * (30 * 512 + 1)]);
        for bits in (0..=u32::MAX).step_by(0xFFB) {
            check(ordinary_short_to_nnp(bits), short_to_nnp(bits));
        }
        assert_eq!(ordinary_short_to_nnp(0x3F80_0000), [0x3E00, 0]);
    }

    #[test]
    fn nnp_numbers_change_into_tiny_numbers() {
        // A tiny number with an even fraction does not change.
        for bits in (0..0x7C00).step_by(2) {
            assert_eq!(nnp_to_tiny(tiny_to_nnp(bits)[0]), [bits, 0]);
        }
        assert_eq!(nnp_to_tiny(47 << 9), [0x7C00, 0x20]);
        assert_eq!(nnp_to_tiny(0xFFFF), [0xFE00, 0x80]);
        // One half of the smallest number, and a smaller number.
        assert_eq!(nnp_to_tiny(6 << 9), [1, 0x10]);
        assert_eq!(nnp_to_tiny(0x8000 | 5 << 9 | 0x1FF), [0x8000, 0x10]);
    }
}
