// SPDX-License-Identifier: QPL-1.0

//! Types for groups of bits. This module is not a translation.

/// Defines a type that holds the bits of one architected field.
macro_rules! flags {
    (
        $(#[$meta:meta])*
        pub struct $name:ident($bits:ty) {
            $($(#[$item_meta:meta])* $item:ident = $value:expr;)*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Default, PartialEq, Eq)]
        pub struct $name(pub $bits);

        impl $name {
            $($(#[$item_meta])* pub const $item: Self = Self($value);)*

            /// Returns true if no bit is one.
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns true if all bits of `other` are one.
            ///
            /// - `other`: the bits to examine.
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }

            /// Returns true if one or more bits of `other` are one.
            ///
            /// - `other`: the bits to examine.
            pub const fn intersects(self, other: Self) -> bool {
                self.0 & other.0 != 0
            }

            /// Returns the bits without those of `other`.
            ///
            /// - `other`: the bits to remove.
            pub const fn without(self, other: Self) -> Self {
                Self(self.0 & !other.0)
            }

            /// Sets bits to zero.
            ///
            /// - `other`: the bits to remove.
            pub const fn remove(&mut self, other: Self) {
                self.0 &= !other.0;
            }
        }

        impl std::ops::BitOr for $name {
            type Output = Self;

            fn bitor(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }
        }

        impl std::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, other: Self) {
                self.0 |= other.0;
            }
        }

        impl std::ops::BitAnd for $name {
            type Output = Self;

            fn bitand(self, other: Self) -> Self {
                Self(self.0 & other.0)
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, concat!(stringify!($name), "({:X})"), self.0)
            }
        }
    };
}

pub(crate) use flags;
