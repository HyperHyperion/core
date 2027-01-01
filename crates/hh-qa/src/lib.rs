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
pub mod operand;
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

/// Returns the part of a line before the comment character.
///
/// - `text`: the line.
pub(crate) fn without_comment(text: &str) -> &str {
    text.split('#').next().unwrap_or_default().trim()
}

/// Changes hexadecimal digits into bytes. Returns `None` if the text contains
/// other characters, or an odd number of digits. It ignores spaces.
///
/// - `text`: the digits.
pub(crate) fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u32>> =
        text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16)).collect();
    let (pairs, rest) = digits.as_ref()?.as_chunks::<2>();
    rest.is_empty().then(|| pairs.iter().map(|[high, low]| (high << 4 | low) as u8).collect())
}
