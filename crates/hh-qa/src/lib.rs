// SPDX-License-Identifier: QPL-1.0

//! Runs the test scripts of Hyperion on the guest machine.
//!
//! A test script (`.tst`) contains two types of lines:
//!
//! - Operator commands, such as `archlvl z/Arch`, `r 200=...` and `runtest`.
//!   The [`runner`] does them on a [`Machine`](hh_machine::Machine).
//! - Orders, such as `*Testcase`, `*Want` and `*Done`. They tell which results
//!   are correct. The [`Judge`](judge::Judge) examines them.
//!
//! Hyperion writes all results to a log file, and a program in Rexx then
//! examines the log. This crate gives the results directly to the judge.
//!
//! The scripts are not in this repository. See `docs/TESTS.md`.

pub mod judge;
pub mod runner;

/// The script uses a function that this version does not contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

/// Reads a storage size, such as `2`, `64k` or `3G`. Without a letter, the unit
/// is one megabyte. The result is a multiple of 4096 bytes.
///
/// - `text`: the size.
pub(crate) fn storage_size(text: &str) -> Option<u64> {
    let (number, unit) = match text.char_indices().last()? {
        (_, '0'..='9') => (text, 'M'),
        (position, letter) => (&text[..position], letter.to_ascii_uppercase()),
    };
    let shift = match unit {
        'B' => 0,
        'K' => 10,
        'M' => 20,
        'G' => 30,
        'T' => 40,
        'P' => 50,
        'E' => 60,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(1 << shift)?.checked_next_multiple_of(4096)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_storage_sizes() {
        for (text, expected) in [
            ("2", Some(2 << 20)),
            ("64k", Some(64 << 10)),
            ("3g", Some(3 << 30)),
            ("1B", Some(4096)),
            ("16E", None),
            ("-1", None),
            ("k", None),
        ] {
            assert_eq!(storage_size(text), expected, "{text}");
        }
    }
}
