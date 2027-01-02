// SPDX-License-Identifier: QPL-1.0
// ARCHLVL.C    (C) Copyright Jan Jaeger,   2010-2012
//              (C) Copyright "Fish" (David B. Trout), 2018-2019
// Translated to Rust from archlvl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The names and the limits of the architectures.

use std::error::Error;
use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;

use hh_channel::ChannelMode;
use hh_cpu::{Arch, Esa390, S370, ZArch};
use hh_storage::KeyBlock;

/// The architecture that the operator selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Architecture {
    /// S/370.
    S370,
    /// ESA/390.
    Esa390,
    /// z/Architecture.
    #[default]
    ZArch,
}

impl Architecture {
    /// Each name that the operator can use. Uppercase and lowercase are equal.
    const NAMES: [(Self, &'static [&'static str]); 3] = [
        (Self::S370, &["S/370", "S370", "370"]),
        (
            Self::Esa390,
            &[
                "ESA/390", "ESA390", "E390", "E/390", "ESA", "S/390", "OS/390", "S390", "OS390",
                "390",
            ],
        ),
        (Self::ZArch, &["z/Arch", "zArch", "z", "900", "Z900", "z/900", "ESAME", "ESA/ME"]),
    ];

    /// Returns each name that the operator can use for an architecture.
    pub fn names() -> impl Iterator<Item = &'static str> {
        Self::NAMES.iter().flat_map(|(_, names)| names.iter().copied())
    }

    /// Returns the name that the operator sees.
    pub fn name(self) -> &'static str {
        match self {
            Self::S370 => S370::NAME,
            Self::Esa390 => Esa390::NAME,
            Self::ZArch => ZArch::NAME,
        }
    }

    /// Returns the block of storage that one storage key controls.
    pub fn key_block(self) -> KeyBlock {
        match self {
            Self::S370 => S370::KEY_BLOCK,
            Self::Esa390 => Esa390::KEY_BLOCK,
            Self::ZArch => ZArch::KEY_BLOCK,
        }
    }

    /// Returns the type of the channels.
    pub fn channel_mode(self) -> ChannelMode {
        match self {
            Self::S370 => S370::CHANNELS,
            Self::Esa390 => Esa390::CHANNELS,
            Self::ZArch => ZArch::CHANNELS,
        }
    }

    /// Returns the smallest and the largest permitted size of main storage, in
    /// bytes.
    pub fn storage_sizes(self) -> RangeInclusive<u64> {
        match self {
            Self::S370 => 64 << 10..=2 << 30,
            Self::Esa390 => 1 << 20..=2 << 30,
            Self::ZArch => 1 << 20..=u64::MAX,
        }
    }
}

impl fmt::Display for Architecture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// No architecture has this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownArchitecture(pub String);

impl fmt::Display for UnknownArchitecture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "there is no architecture with the name {}", self.0)
    }
}

impl Error for UnknownArchitecture {}

impl FromStr for Architecture {
    type Err = UnknownArchitecture;

    /// Finds an architecture by one of its names.
    ///
    /// - `name`: the name, in uppercase or lowercase.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::NAMES
            .iter()
            .find(|(_, names)| names.iter().any(|known| known.eq_ignore_ascii_case(name)))
            .map(|&(architecture, _)| architecture)
            .ok_or_else(|| UnknownArchitecture(name.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_architecture_by_each_name() {
        for (name, expected) in [
            ("s/370", Architecture::S370),
            ("390", Architecture::Esa390),
            ("z", Architecture::ZArch),
            ("esame", Architecture::ZArch),
        ] {
            assert_eq!(name.parse(), Ok(expected));
        }
        assert!("vax".parse::<Architecture>().is_err());
    }

    #[test]
    fn the_first_name_is_the_name_that_the_operator_sees() {
        for (architecture, names) in Architecture::NAMES {
            assert_eq!(architecture.name(), names[0]);
        }
    }
}
