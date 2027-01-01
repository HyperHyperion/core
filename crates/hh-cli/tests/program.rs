// SPDX-License-Identifier: QPL-1.0

//! Tests of the program with a text input.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A directory for the files of a test.
struct Directory(PathBuf);

impl Directory {
    /// Makes the directory and its files.
    ///
    /// - `name`: a different name for each test.
    /// - `files`: the names and the contents of the files.
    fn new(name: &str, files: &[(&str, &[u8])]) -> Self {
        let path = std::env::temp_dir().join(format!("hh-cli-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        for (file, contents) in files {
            fs::write(path.join(file), contents).unwrap();
        }
        Self(path)
    }

    /// Runs the program in the directory until it ends.
    ///
    /// - `arguments`: the arguments.
    /// - `input`: the lines that the operator types.
    fn run(&self, arguments: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hyperhyperion"))
            .args(arguments)
            .current_dir(&self.0)
            .env_remove("HERCULES_CNF")
            .env_remove("HERCULES_RC")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A program that ends immediately does not read its input.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    /// Runs the program, which must be successful, and returns its output.
    ///
    /// - `arguments`, `input`: see [`Directory::run`].
    fn output(&self, arguments: &[&str], input: &str) -> String {
        let output = self.run(arguments, input);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{error}");
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const CONFIG: &[u8] = b"# A small machine
ARCHLVL S/370
MAINSIZE $(SIZE=1M)
PANRATE FAST
000E 1403 print.txt
message the configuration is complete
";

#[test]
fn a_session_does_the_configuration_the_script_and_the_input() {
    let directory = Directory::new(
        "session",
        &[("hercules.cnf", CONFIG), ("hercules.rc", b"message the script runs\n")],
    );
    let output = directory.output(&["-s", "SIZE=2M"], "mainsize\nnonsense\n\nquit\n");
    let expected = [
        "HyperHyperion ",
        "PANRATE has no effect",
        "the configuration is complete",
        "the script runs",
        "MAINSIZE 2M",
        "the command \"nonsense\" does not exist",
        "The system ended.",
    ];
    let mut rest = output.as_str();
    for text in expected {
        rest = rest.split_once(text).unwrap_or_else(|| panic!("no {text:?} in {output}")).1;
    }
}

#[test]
fn an_incorrect_start_has_an_error_message() {
    let directory = Directory::new("errors", &[("bad.cnf", b"MAINSIZE x\n")]);
    for (arguments, message) in [
        (&[][..], "There is no configuration file. Give its name with the option -f.\n"),
        (&["-f", "bad.cnf"], "bad.cnf, line 1: "),
        (&["config", "check", "bad.cnf"], "bad.cnf, line 1: "),
        (&["config", "convert", "bad.cnf", "new.toml"], "bad.cnf, line 1: "),
    ] {
        let output = directory.run(arguments, "");
        assert_eq!(output.status.code(), Some(1));
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.starts_with(message), "{error}");
    }
    assert!(!directory.0.join("new.toml").exists());
}

#[test]
fn a_configuration_gets_a_different_format() {
    let directory = Directory::new("convert", &[("old.cnf", CONFIG)]);
    let result = directory.run(&["config", "convert", "old.cnf", "new.toml"], "");
    let messages = String::from_utf8(result.stderr).unwrap();
    assert!(messages.contains("does not contain the comments"), "{messages}");
    assert!(messages.contains("the values of the symbols"), "{messages}");

    let read = |name: &str| fs::read_to_string(Path::new(&directory.0).join(name)).unwrap();
    assert!(read("new.toml").contains("main_storage = \"1M\""), "{}", read("new.toml"));
    assert!(directory.output(&["config", "check", "new.toml"], "").contains("new.toml is correct"));
    directory.output(&["config", "convert", "new.toml", "new.json"], "");
    directory.output(&["config", "convert", "new.json", "new.yaml"], "");
    directory.output(&["config", "convert", "new.yaml", "last.toml"], "");
    assert_eq!(read("new.toml"), read("last.toml"));

    let again = directory.run(&["config", "convert", "old.cnf", "new.toml"], "");
    assert!(!again.status.success(), "the program must not replace a file");
}
