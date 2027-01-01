// SPDX-License-Identifier: QPL-1.0

//! Tests of the script runner, with scripts that are not from Hyperion.

use std::path::{Path, PathBuf};
use std::{fs, process};

use hh_qa::runner::{Outcome, run_file};

/// The first lines of each script. The program calculates 2 + 3 in register 1,
/// stores it at address 800 and waits.
const START: &str = "*Testcase add
# A comment.
sysclear
archlvl z/Arch
r 1A0=00000001800000000000000000000200
r 1D0=0002000180000000FFFFFFFFDEADDEAD
r 200=A7180002 A71A0003 50100800 B2B20300
r 300=00020001800000000000000000000000
";

/// A script in the temporary directory. The test deletes it at the end.
struct Script(PathBuf);

impl Script {
    /// Writes a script.
    ///
    /// - `name`: a name that no other test uses.
    /// - `text`: the lines.
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-qa-{}-{name}.tst", process::id()));
        fs::write(&path, text).unwrap();
        Self(path)
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Runs the start of the script and more lines.
///
/// - `name`: a name that no other test uses.
/// - `lines`: the lines after [`START`].
fn run(name: &str, lines: &str) -> Outcome {
    run_file(&Script::new(name, &format!("{START}{lines}")).0)
}

/// Returns the line numbers of the failures.
fn failed_lines(outcome: Outcome) -> Vec<usize> {
    match outcome {
        Outcome::Failed(verdict) => verdict.failures.iter().map(|failure| failure.line).collect(),
        other => panic!("the script did not fail: {other:?}"),
    }
}

#[test]
fn a_correct_program_passes() {
    let lines = "runtest .1\n*Compare\nr 800.4\n*Want \"sum\" 00000005\ngpr\n*Gpr 1 5\n*Done\n";
    assert_eq!(run("pass", lines), Outcome::Passed);
}

#[test]
fn each_incorrect_result_is_a_failure() {
    let lines = "runtest .1\nr 800.4\n*Want 00000006\n*Program 7\n*Done\n";
    assert_eq!(failed_lines(run("fail", lines)), [11, 13]);
}

#[test]
fn only_the_last_line_of_a_display_counts() {
    let lines = "r 9F0=0102\nr A00=0304\nr 9F0.12\n*Want 0304\nr 9FE.4\n*Want 0304\n*Done nowait\n";
    assert_eq!(run("lines", lines), Outcome::Passed);
}

#[test]
fn a_test_can_continue_after_a_supervisor_call() {
    // The program does `SVC 1`, and then adds 1 to register 1.
    let lines = "r 1C0=00020001800000000000000000000000
r 200=0A01 A71A0001 B2B20300
runtest .1
runtest svc .1
gpr
*Gpr 1 1
*Done
";
    assert_eq!(run("svc", lines), Outcome::Passed);
}

#[test]
fn a_program_that_does_not_stop_is_a_failure() {
    // The program is `BRC 15,*`.
    let lines = "r 200=A7F40000\nruntest .1\n*Done nowait\n";
    assert_eq!(failed_lines(run("loop", lines)), [10]);
}

#[test]
fn a_script_without_a_result_does_not_pass() {
    assert_eq!(failed_lines(run("empty", "")), []);
}

#[test]
fn an_unknown_command_gives_the_line_and_the_reason() {
    let Outcome::Unsupported { line, reason } = run("unknown", "\nipl 190\n") else {
        panic!("the command is not known");
    };
    assert_eq!((line, reason.0.as_str()), (10, "the command ipl 190"));
    assert!(matches!(run_file(Path::new("/no/file.tst")), Outcome::Unsupported { .. }));
}
