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

#[test]
fn a_disk_image_gets_a_different_format() {
    let directory = Directory::new("disk", &[("text", b"no disk")]);
    let run = |line: &str| directory.run(&line.split(' ').collect::<Vec<_>>(), "");
    let output = |line: &str| {
        let result = run(line);
        assert!(result.status.success(), "{line}: {}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(output("disk create a.ckd 2311 vol001 -s 3"), "a.ckd is ready\n");
    assert_eq!(output("disk copy a.ckd b.cckd -c zlib"), "b.cckd is ready\n");
    assert_eq!(output("disk check b.cckd"), "b.cckd is correct\n");
    let info = output("disk info b.cckd");
    for text in ["2311-1", "3 cylinders with 10 tracks", "VOL001", "compressed with zlib"] {
        assert!(info.contains(text), "{info}");
    }
    output("disk copy b.cckd c.ckd");
    let read = |name: &str| fs::read(directory.0.join(name)).unwrap();
    assert!(read("a.ckd") == read("c.ckd"));
    output("disk create d 3340-35 --alternate --compress bzip2 --large");
    let info = output("disk info d");
    assert!(info.contains("349 cylinders") && info.contains("no label"), "{info}");
    output("disk create e 3370");
    assert!(output("disk info e").contains("558000 blocks"));

    for (line, message) in [
        ("disk create a.ckd 2311 vol001", "a.ckd: "),
        ("dataset list a.ckd", "the disk does not have a table of contents"),
        ("dataset list e", "e: the data sets of a disk with blocks"),
        ("dataset list missing", "missing: "),
        ("disk create f 1234 vol001", "the disk type 1234 does not exist"),
        ("disk create f 2311 toolong", "f: the name of the volume"),
        ("disk info text", "text: the file is not a disk image"),
        ("disk copy a.ckd b.cckd", "b.cckd: "),
    ] {
        let result = run(line);
        assert_eq!(result.status.code(), Some(1));
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.starts_with(message), "{error}");
    }
}

#[test]
fn a_new_disk_gets_data_sets_from_files() {
    let description = b"# The test disk
test01 2311 5
user.cards seq cards trk 1 0 0 ps fb 8 16
user.lib empty trk 2 1 4 po fb 80 800
";
    let directory = Directory::new("dataset", &[("layout", description), ("cards", b"AAAAAAAABB")]);
    let run = |line: &str| directory.output(&line.split(' ').collect::<Vec<_>>(), "");
    assert_eq!(run("dataset load layout disk -c zlib"), "disk is ready\n");
    let list = run("dataset list disk user.*");
    assert!(list.contains("USER.CARDS") && list.contains("USER.LIB"), "{list}");
    assert_eq!(run("dataset read disk user.cards"), "AAAAAAAABB\0\0\0\0\0\0");
    let result = directory.run(&["dataset", "load", "layout", "disk"], "");
    assert_eq!(result.status.code(), Some(1));
    let error = String::from_utf8(result.stderr).unwrap();
    assert!(error.starts_with("disk: "), "{error}");
}

#[test]
fn a_tape_is_made_copied_and_read() {
    let directory = Directory::new("tape", &[]);
    let run = |line: &str| directory.output(&line.split(' ').collect::<Vec<_>>(), "");
    assert_eq!(run("tape create a.het vol001 owner"), "a.het is ready\n");
    let list = run("tape list a.het");
    assert!(list.starts_with("Tape VOL001 with the format HET\n"), "{list}");
    assert_eq!(run("tape copy a.het b.aws"), "b.aws is ready\n");
    let map = run("tape map b.aws");
    assert!(map.contains("Format AWS") && map.contains("VOL1VOL001"), "{map}");
    let text = run("tape read b.aws --no-labels --text");
    assert!(text.starts_with("VOL1VOL001") && text.lines().count() == 2, "{text}");
    assert_eq!(directory.run(&["tape", "read", "b.aws", "-n", "-b"], "").stdout.len(), 160);
    let split = run("tape split b.aws c.aws 1 d.aws");
    assert_eq!(split, "c.aws is ready and has 1 files\nd.aws is ready and has 0 files\n");

    for (line, message) in [
        ("tape read b.aws", "the tape does not have the data set 1"),
        ("tape list missing.aws", "missing.aws: "),
        ("tape create a.het", "a.het: "),
        ("tape split b.aws e.aws x", "the number of files x is not correct"),
    ] {
        let result = directory.run(&line.split(' ').collect::<Vec<_>>(), "");
        assert_eq!(result.status.code(), Some(1));
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.starts_with(message), "{error}");
    }
}

#[test]
fn files_of_the_host_go_to_tapes() {
    let directory = Directory::new(
        "host-files",
        &[
            ("a.txt", b"one\ntwo\n"),
            ("b.bin", &[7; 100]),
            ("list", b"a.txt\nBIN b.bin\n"),
            ("in.ctl", b"a text a1 v t a.txt\nb data a1 f 100 b b.bin\n"),
            ("out.ctl", b"a text a1 v t new.txt\nc data a1 f 100 b new.bin\n"),
        ],
    );
    let run = |line: &str| directory.output(&line.split(' ').collect::<Vec<_>>(), "");
    let built = run("tape build a.aws @list --volume vol001 --dataset my.data --separate");
    assert_eq!(built, "The data set 1 has 2 blocks\nThe data set 2 has 2 blocks\na.aws is ready\n");
    assert!(run("tape list a.aws").contains("MY.DATA.F0002"));
    assert_eq!(run("tape read a.aws --text"), "one\ntwo\n");

    assert_eq!(run("tape cms dump in.ctl b.het --tape-command"), "b.het is ready\n");
    let list = run("tape cms list b.het");
    assert!(list.contains("B        DATA     A1   F        100        1"), "{list}");
    let result = directory.run(&["tape", "cms", "load", "out.ctl", "b.het"], "");
    let error = String::from_utf8(result.stderr).unwrap();
    assert_eq!(error, "the tape does not have these files: C DATA\n");
    assert_eq!(fs::read(directory.0.join("new.txt")).unwrap(), b"one\ntwo\n");
}
