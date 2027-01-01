// SPDX-License-Identifier: QPL-1.0

//! Tests of the line printers.

use hh_channel::{ChannelStatus, UnitStatus};

use crate::support::{Bench, End, GOOD, TestFile, control, ends, guest, read, write};

/// The names of all printers.
const ALL: [&str; 3] = ["1403", "3203", "3211"];

#[test]
fn a_program_prints_lines() {
    for name in ALL {
        let paper = TestFile::new(&format!("print-{name}"), b"");
        let bench = Bench::new(name, &[paper.path(), "crlf"]);
        let steps = [
            write(0x09, &guest("one ")),
            write(0x01, &guest("two")),
            control(0x0B),
            control(0x93),
            write(0x89, &guest("end")),
        ];
        assert_eq!(bench.run(&steps), GOOD, "{name}");
        // Channel 2 is at line 7.
        assert_eq!(paper.text(), "one\r\ntwo\r\r\n\n\n\n\nend\r\x0C", "{name}");
    }
}

#[test]
fn a_program_can_use_data_chains() {
    let paper = TestFile::new("chain", b"");
    let bench = Bench::new("1403", &[paper.path()]);
    // The code of the second command word has no function.
    let first = write(0x09, &guest("two ")).chain_data();
    assert_eq!(bench.run(&[first, write(0x09, &guest("parts"))]), GOOD);
    assert_eq!(paper.text(), "two parts\n");
}

#[test]
fn only_the_3203_examines_the_length_of_control_commands() {
    for name in ALL {
        let paper = TestFile::new(&format!("length-{name}"), b"");
        let bench = Bench::new(name, &[paper.path()]);
        let end = bench.run(&[write(0x0B, &[0]), write(0x0B, &[0])]);
        let has_error = end.channel == ChannelStatus::INCORRECT_LENGTH;
        assert_eq!(has_error, name == "3203", "{name}");
    }
}

#[test]
fn the_printer_reports_the_channels_of_the_form() {
    let paper = TestFile::new("form", b"");
    let bench = Bench::new("3211", &[paper.path(), "lpp=10", "fcb=1:1,9:3,12:5"]);
    let end = bench.run(&[write(0x11, &guest("a"))]);
    assert_eq!(end, ends(UnitStatus::FAILED));
    assert_eq!(bench.sense(2), [0x01, 0x00]);
    let end = bench.run(&[write(0x11, &guest("b"))]);
    assert_eq!(end, ends(UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION));
    assert_eq!(bench.run(&[write(0x99, &guest("c"))]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x18, 0x10]);
}

#[test]
fn a_1403_stops_if_the_tape_does_not_have_the_channel() {
    let paper = TestFile::new("tape", b"");
    let bench = Bench::new("1403", &[paper.path(), "cctape=(1=1)"]);
    assert_eq!(bench.run(&[control(0x93)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(2), [0x40, 0x00]);
    assert!(bench.panel.describe().ends_with("(stopped)"));
    // The printer does not accept a command until the operator starts it.
    assert_eq!(bench.run(&[control(0x03)]).unit, UnitStatus::UNIT_CHECK);
    bench.panel.start().unwrap();
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(bench.run(&[write(0x09, &guest("x"))]), GOOD);
}

#[test]
fn a_program_loads_and_reads_the_forms_control_buffer() {
    for name in ["3203", "3211"] {
        let paper = TestFile::new(&format!("load-{name}"), b"");
        let bench = Bench::new(name, &[paper.path()]);
        let form = [0x11, 0x00, 0x02, 0x1C];
        let size: u16 = if name == "3203" { 256 } else { 180 };
        assert_eq!(bench.run(&[write(0x63, &form)]), GOOD);
        assert_eq!(bench.run(&[control(0x07), read(0x12, size)]), GOOD);
        assert_eq!(bench.data(1, 6), [0x11, 0x00, 0x02, 0x1C, 0x00, 0x00]);
        // Only the 3211 ignores the bytes after the last line.
        let longer = bench.run(&[write(0x63, &[0x01, 0x10, 0x00])]);
        let expected = if name == "3203" {
            End { channel: ChannelStatus::INCORRECT_LENGTH, residual: 1, ..GOOD }
        } else {
            GOOD
        };
        assert_eq!(longer, expected);
        assert_eq!(bench.run(&[write(0x63, &[0x01, 0x0D]).quiet()]).unit, UnitStatus::FAILED);
        assert_eq!(bench.sense(2), [0x02, 0x00]);
        // The program must use the gate command first.
        assert_eq!(bench.run(&[read(0x12, size)]).unit, UnitStatus::UNIT_CHECK);
        assert_eq!(bench.sense(2), [0x80, 0x00]);
    }
}

#[test]
fn a_program_loads_the_characters() {
    let characters = [0xC1; 240];
    let paper = TestFile::new("train", b"");
    let bench = Bench::new("1403", &[paper.path()]);
    assert_eq!(bench.run(&[write(0xFB, &characters)]).unit, UnitStatus::UNIT_CHECK);
    assert_eq!(bench.sense(1), [0x80]);
    let steps = [control(0xEB), write(0xF3, &characters), write(0x09, &guest("abc"))];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.run(&[control(0xEB), write(0xFB, &characters[1..])]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x02]);
    assert_eq!(paper.text(), "ABC\n");

    let paper = TestFile::new("train-3211", b"");
    let bench = Bench::new("3211", &[paper.path()]);
    assert_eq!(bench.run(&[write(0xFB, &[0xC2; 432])]), GOOD);
    assert_eq!(bench.run(&[control(0x07), read(0x0A, 432)]), GOOD);
    assert_eq!(bench.data(1, 432), [0xC2; 432]);
    assert_eq!(bench.run(&[control(0x43), write(0x09, &guest("abc"))]), GOOD);
    assert_eq!(paper.text(), "ABC\n");
}

#[test]
fn a_program_examines_the_line_buffer() {
    let paper = TestFile::new("buffer", b"");
    let bench = Bench::new("3211", &[paper.path()]);
    assert_eq!(bench.run(&[write(0x09, &guest("text")), read(0x02, 132)]), GOOD);
    assert_eq!(bench.data(1, 5), [&guest("text")[..], &[0]].concat());
    assert_eq!(bench.run(&[write(0x05, &[1, 2, 3]), read(0x02, 132)]), GOOD);
    assert_eq!(bench.data(1, 4), [1, 2, 3, 0]);
    assert_eq!(bench.run(&[read(0x06, 132)]), GOOD);
    assert_eq!(bench.data(0, 132), [4; 132]);
    // The paper is at line 2. The printer adds 1 and sends the bits from right to left.
    assert_eq!(bench.run(&[control(0x07), read(0x06, 1)]), GOOD);
    assert_eq!(bench.data(1, 1), [0xC0]);
    assert_eq!(paper.text(), "text\n");
    // Only the 1403 has the diagnostic commands with a movement.
    assert_eq!(bench.run(&[write(0x0D, &[1])]).unit, UnitStatus::UNIT_CHECK);
}

#[test]
fn incorrect_options_are_errors() {
    let paper = TestFile::new("options", b"old");
    let file = paper.path();
    for (name, arguments) in [
        ("1403", &["fcb=legacy"][..]),
        ("1403", &["index=1"]),
        ("3211", &["cctape=legacy"]),
        ("3211", &["index=32"]),
        ("3211", &["lpi=7"]),
        ("3211", &["lpp=180"]),
        ("3211", &["lpp=0"]),
        ("3211", &["lpp=60"]),
        ("3211", &["sockdev", "crlf"]),
        ("3211", &["other"]),
    ] {
        let arguments = [&[file], arguments].concat();
        assert!(Bench::configure(name, &arguments).is_err(), "{arguments:?}");
    }
    // An incorrect configuration does not erase the file.
    assert_eq!(paper.text(), "old");
    for (name, arguments) in [
        ("1403", &["lpp=88", "cctape=fcb2id1", "append"][..]),
        ("3203", &["fcb=fcb2std", "index=-5", "lpi=8", "noclear", "fcbcheck"]),
    ] {
        Bench::new(name, &[&[file], arguments].concat());
    }
    assert_eq!(paper.text(), "old");
}
