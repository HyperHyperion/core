// SPDX-License-Identifier: QPL-1.0

//! Tests of the programs that receive output. They are not in the same process as the tests of
//! the sockets, because a new program has copies of all open sockets for a short time.
#![cfg(unix)]

use std::io::Write;
use std::time::{Duration, Instant};

use hh_host::program::Program;

#[test]
fn a_program_gets_the_data() {
    let path = std::env::temp_dir().join(format!("hh-program-{}", std::process::id()));
    let mut program = Program::start(&format!("cat > '{}'", path.display())).unwrap();
    program.write_all(b"two lines\nof text\n").unwrap();
    drop(program);
    // The program continues after the device closed the pipe.
    let start = Instant::now();
    while std::fs::read(&path).unwrap_or_default() != b"two lines\nof text\n" {
        assert!(start.elapsed() < Duration::from_secs(10), "the program did not write the data");
        std::thread::sleep(Duration::from_millis(1));
    }
    std::fs::remove_file(path).unwrap();
}
