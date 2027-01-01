// SPDX-License-Identifier: QPL-1.0
// ZVECTOR.C    (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright Roger Bowler, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from zvector.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The vector facility and its enhancements: vector registers, and instructions that do an
//! operation on all elements of a vector.
//!
//! The lists in this file contain the operations for one element. See
//! [`vector`](crate::vector) for the code that applies them to all elements.

mod decimal;
mod float;
mod integer;
mod neural;
mod permute;
mod shift;
mod storage;
mod string;

pub use decimal::{
    VectorPackedDecimal, VectorPackedDecimalEnhancements1, VectorPackedDecimalEnhancements2,
    VectorPackedDecimalEnhancements3,
};
pub use neural::NeuralNetworkAssist;

use crate::arch::ZArch;
use crate::cpu::Cpu;
use crate::feature::Feature;
use crate::format::{VrrA, VrrB, VrrC, VrrD, VrrE, VrsA};
use crate::instruction_set::Installer;
use crate::vector::{Element, Narrow, Vector, VectorInstaller, with_element};

/// The first vector-enhancements facility.
const ENHANCEMENTS_1: u16 = 135;

/// The type of the CPU, for shorter lines.
type C = Cpu<ZArch>;

/// An instruction format in which all sources are vector registers.
trait Sources<const COUNT: usize> {
    /// Reads the sources.
    ///
    /// - `cpu`: the CPU that executes the instruction.
    fn sources(&self, cpu: &C) -> [Vector; COUNT];
}

impl Sources<1> for VrrA {
    #[inline(always)]
    fn sources(&self, cpu: &C) -> [Vector; 1] {
        [cpu.vector(self.v2)]
    }
}

impl Sources<2> for VrrB {
    #[inline(always)]
    fn sources(&self, cpu: &C) -> [Vector; 2] {
        [cpu.vector(self.v2), cpu.vector(self.v3)]
    }
}

impl Sources<2> for VrrC {
    #[inline(always)]
    fn sources(&self, cpu: &C) -> [Vector; 2] {
        [cpu.vector(self.v2), cpu.vector(self.v3)]
    }
}

impl Sources<3> for VrrD {
    #[inline(always)]
    fn sources(&self, cpu: &C) -> [Vector; 3] {
        [cpu.vector(self.v2), cpu.vector(self.v3), cpu.vector(self.v4)]
    }
}

impl Sources<3> for VrrE {
    #[inline(always)]
    fn sources(&self, cpu: &C) -> [Vector; 3] {
        [cpu.vector(self.v2), cpu.vector(self.v3), cpu.vector(self.v4)]
    }
}

/// The operation uses elements of the size in the instruction.
type Same<E> = E;

/// The operation uses elements of double size. Each of them contains an even and an odd
/// element of the size in the instruction.
type Double<E> = <E as Narrow>::Wide;

/// Adds instructions that do the same operation on all elements. Each line has the operation
/// code, the mnemonic, the types of the elements, and the operation. The operation has one
/// parameter for each source vector. Types after a facility number need that facility.
///
/// - `$set`: receives the instructions.
/// - `$format`, `$size`: the instruction format, and its field with the element size.
/// - `$lane`: [`Same`] or [`Double`].
macro_rules! elementwise {
    ($set:ident, $format:ident.$size:ident, $lane:ident:
        $($code:literal $mnemonic:literal [$($types:tt)*] |$($source:ident),+| $result:expr;)*
    ) => {$(
        $set.add($code, $mnemonic, |cpu: &mut C, op: $format| {
            let sources = op.sources(cpu);
            let result = with_element!(cpu, op.$size.number(), [$($types)*], E => {
                elementwise!(@apply sources, $lane<E>, |$($source),+| $result)
            });
            cpu.set_vector(op.v1, result);
            Ok(())
        });
    )*};
    (@apply $sources:ident, $lane:ty, |$a:ident| $result:expr) => {{
        let [a] = $sources;
        a.map::<$lane>(|$a| $result)
    }};
    (@apply $sources:ident, $lane:ty, |$a:ident, $b:ident| $result:expr) => {{
        let [a, b] = $sources;
        a.zip::<$lane>(b, |$a, $b| $result)
    }};
    (@apply $sources:ident, $lane:ty, |$a:ident, $b:ident, $c:ident| $result:expr) => {{
        let [a, b, c] = $sources;
        a.zip3::<$lane>(b, c, |$a, $b, $c| $result)
    }};
}

/// Adds instructions that compare elements. An element of the result has only ones if the
/// condition is true. The lines have the same form as in [`elementwise`].
macro_rules! comparison {
    ($set:ident: $($code:literal $mnemonic:literal [$($types:tt)*]
        |$a:ident, $b:ident| $result:expr;)*
    ) => {$(
        $set.add($code, $mnemonic, |cpu: &mut C, op: VrrB| {
            let [first, second] = op.sources(cpu);
            let result = with_element!(cpu, op.m4.number(), [$($types)*], E => {
                first.zip::<E>(second, |$a, $b| E::mask($result))
            });
            cpu.set_vector(op.v1, result);
            if op.m5.number() & 1 != 0 {
                cpu.psw.condition = integer::condition_of_mask(result);
            }
            Ok(())
        });
    )*};
}

/// Adds instructions that move the bits of each element by a number of bits from the
/// instruction. The lines have the same form as in [`elementwise`].
macro_rules! element_shift {
    ($set:ident: $($code:literal $mnemonic:literal [$($types:tt)*]
        |$a:ident, $count:ident| $result:expr;)*
    ) => {$(
        $set.add($code, $mnemonic, |cpu: &mut C, op: VrsA| {
            let count = cpu.address(op.a2) as u32;
            let source = cpu.vector(op.v3);
            let result = with_element!(cpu, op.m4.number(), [$($types)*], E => {
                let $count = count % E::BITS;
                source.map::<E>(|$a| $result)
            });
            cpu.set_vector(op.v1, result);
            Ok(())
        });
    )*};
}

/// The vector facility.
#[derive(Clone, Copy, Debug)]
pub struct VectorFacility;

impl Feature<ZArch> for VectorFacility {
    fn name(&self) -> &'static str {
        "vector"
    }

    fn facilities(&self) -> &'static [u16] {
        &[129]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["z-architecture", "binary-float"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        let set = &mut VectorInstaller(set);
        storage::install(set);
        permute::install(set);
        shift::install(set);
        integer::install(set);
        string::install(set);
        float::install(set);

        // The element size 198 in these lists is the third vector-enhancements facility.
        elementwise! { set, VrrA.m3, Same:
            0xE750 "VPOPCT" [u8; 135: u16 u32 u64] |a| Element::from_count(a.count_ones());
            0xE752 "VCTZ" [u8 u16 u32 u64; 198: u128] |a| Element::from_count(a.trailing_zeros());
            0xE753 "VCLZ" [u8 u16 u32 u64; 198: u128] |a| Element::from_count(a.leading_zeros());
            0xE7DE "VLC" [i8 i16 i32 i64; 198: i128] |a| a.wrapping_neg();
            0xE7DF "VLP" [i8 i16 i32 i64; 198: i128]
                |a| if a < Element::flag(false) { a.wrapping_neg() } else { a };
        }

        elementwise! { set, VrrC.m4, Same:
            // Addition and subtraction.
            0xE7F3 "VA" [u8 u16 u32 u64 u128] |a, b| a.wrapping_add(b);
            0xE7F7 "VS" [u8 u16 u32 u64 u128] |a, b| a.wrapping_sub(b);
            0xE7F1 "VACC" [u8 u16 u32 u64 u128] |a, b| Element::flag(a.wrapping_add(b) < a);
            0xE7F5 "VSCBI" [u8 u16 u32 u64 u128] |a, b| Element::flag(a >= b);
            0xE7F0 "VAVGL" [u8 u16 u32 u64; 198: u128] |a, b| a.average(b);
            0xE7F2 "VAVG" [i8 i16 i32 i64; 198: i128] |a, b| a.average(b);

            // The smaller and the larger number.
            0xE7FC "VMNL" [u8 u16 u32 u64; 198: u128] |a, b| a.min(b);
            0xE7FD "VMXL" [u8 u16 u32 u64; 198: u128] |a, b| a.max(b);
            0xE7FE "VMN" [i8 i16 i32 i64; 198: i128] |a, b| a.min(b);
            0xE7FF "VMX" [i8 i16 i32 i64; 198: i128] |a, b| a.max(b);

            // A half of the product.
            0xE7A1 "VMLH" [u8 u16 u32; 198: u64 u128]
                |a, b| a.multiply_add_high(b, Element::flag(false));
            0xE7A2 "VML" [u8 u16 u32; 198: u64 u128] |a, b| a.wrapping_mul(b);
            0xE7A3 "VMH" [i8 i16 i32; 198: i64 i128]
                |a, b| a.multiply_add_high(b, Element::flag(false));

            // Shifts. Each element has its own number of bits.
            0xE770 "VESLV" [u8 u16 u32 u64] |a, count| a << count.shift_count();
            0xE773 "VERLLV" [u8 u16 u32 u64] |a, count| a.rotate_left(count.shift_count());
            0xE778 "VESRLV" [u8 u16 u32 u64] |a, count| a >> count.shift_count();
            0xE77A "VESRAV" [i8 i16 i32 i64] |a, count| a >> count.shift_count();
        }

        // The full product of each second element.
        elementwise! { set, VrrC.m4, Double:
            0xE7A4 "VMLE" [u8 u16 u32; 198: u64]
                |a, b| a.even_half().wrapping_mul(b.even_half());
            0xE7A5 "VMLO" [u8 u16 u32; 198: u64]
                |a, b| a.odd_half().wrapping_mul(b.odd_half());
            0xE7A6 "VME" [i8 i16 i32; 198: i64]
                |a, b| a.even_half().wrapping_mul(b.even_half());
            0xE7A7 "VMO" [i8 i16 i32; 198: i64]
                |a, b| a.odd_half().wrapping_mul(b.odd_half());
        }

        elementwise! { set, VrrD.m5, Same:
            0xE7A9 "VMALH" [u8 u16 u32; 198: u64 u128] |a, b, c| a.multiply_add_high(b, c);
            0xE7AA "VMAL" [u8 u16 u32; 198: u64 u128] |a, b, c| a.wrapping_mul(b).wrapping_add(c);
            0xE7AB "VMAH" [i8 i16 i32; 198: i64 i128] |a, b, c| a.multiply_add_high(b, c);

            // Parts of an addition or a subtraction of more than 128 bits.
            0xE7BB "VAC" [u128] |a, b, carry| a.carrying_add(b, carry & 1 != 0).0;
            0xE7B9 "VACCC" [u128] |a, b, carry| a.carrying_add(b, carry & 1 != 0).1.into();
            0xE7BF "VSBI" [u128] |a, b, carry| a.carrying_add(!b, carry & 1 != 0).0;
            0xE7BD "VSBCBI" [u128] |a, b, carry| a.carrying_add(!b, carry & 1 != 0).1.into();
        }

        elementwise! { set, VrrD.m5, Double:
            0xE7AC "VMALE" [u8 u16 u32; 198: u64]
                |a, b, c| a.even_half().wrapping_mul(b.even_half()).wrapping_add(c);
            0xE7AD "VMALO" [u8 u16 u32; 198: u64]
                |a, b, c| a.odd_half().wrapping_mul(b.odd_half()).wrapping_add(c);
            0xE7AE "VMAE" [i8 i16 i32; 198: i64]
                |a, b, c| a.even_half().wrapping_mul(b.even_half()).wrapping_add(c);
            0xE7AF "VMAO" [i8 i16 i32; 198: i64]
                |a, b, c| a.odd_half().wrapping_mul(b.odd_half()).wrapping_add(c);
        }

        comparison! { set:
            0xE7F8 "VCEQ" [u8 u16 u32 u64; 198: u128] |a, b| a == b;
            0xE7F9 "VCHL" [u8 u16 u32 u64; 198: u128] |a, b| a > b;
            0xE7FB "VCH" [i8 i16 i32 i64; 198: i128] |a, b| a > b;
        }

        element_shift! { set:
            0xE730 "VESL" [u8 u16 u32 u64] |a, count| a << count;
            0xE733 "VERLL" [u8 u16 u32 u64] |a, count| a.rotate_left(count);
            0xE738 "VESRL" [u8 u16 u32 u64] |a, count| a >> count;
            0xE73A "VESRA" [i8 i16 i32 i64] |a, count| a >> count;
        }
    }
}

/// The instructions of the first vector-enhancements facility.
#[derive(Clone, Copy, Debug)]
pub struct VectorEnhancements1;

impl Feature<ZArch> for VectorEnhancements1 {
    fn name(&self) -> &'static str {
        "vector-enhancements-1"
    }

    fn facilities(&self) -> &'static [u16] {
        &[ENHANCEMENTS_1]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["vector"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        let set = &mut VectorInstaller(set);
        integer::install_enhancements_1(set);
        permute::install_enhancements_1(set);
        float::install_enhancements_1(set);
    }
}

/// The instructions of the second vector-enhancements facility.
#[derive(Clone, Copy, Debug)]
pub struct VectorEnhancements2;

impl Feature<ZArch> for VectorEnhancements2 {
    fn name(&self) -> &'static str {
        "vector-enhancements-2"
    }

    fn facilities(&self) -> &'static [u16] {
        &[148]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["vector-enhancements-1"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        let set = &mut VectorInstaller(set);
        storage::install_reversed(set);
        shift::install_enhancements_2(set);
        string::install_enhancements_2(set);
    }
}

/// The instructions and the larger elements of the third vector-enhancements facility.
#[derive(Clone, Copy, Debug)]
pub struct VectorEnhancements3;

impl Feature<ZArch> for VectorEnhancements3 {
    fn name(&self) -> &'static str {
        "vector-enhancements-3"
    }

    fn facilities(&self) -> &'static [u16] {
        &[198]
    }

    fn requires(&self) -> &'static [&'static str] {
        &["vector-enhancements-2"]
    }

    fn install(&self, set: &mut Installer<ZArch>) {
        let set = &mut VectorInstaller(set);
        integer::install_enhancements_3(set);
        permute::install_enhancements_3(set);
    }
}
