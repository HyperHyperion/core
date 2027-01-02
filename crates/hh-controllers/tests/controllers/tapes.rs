// SPDX-License-Identifier: QPL-1.0

//! Tests of the tape drives.

use std::fs;

use hh_channel::{ChannelStatus, UnitStatus};

use crate::support::{Bench, End, GOOD, TestFile, control, ends, guest, read, write};

const WRITE: u8 = 0x01;
const READ: u8 = 0x02;
const REWIND: u8 = 0x07;
const READ_BACKWARD: u8 = 0x0C;
const UNLOAD: u8 = 0x0F;
const WRITE_MARK: u8 = 0x1F;
const READ_BLOCK_NUMBER: u8 = 0x22;
const BACKWARD_BLOCK: u8 = 0x27;
const BACKWARD_FILE: u8 = 0x2F;
const FORWARD_BLOCK: u8 = 0x37;
const FORWARD_FILE: u8 = 0x3F;
const LOCATE: u8 = 0x4F;
const DISPLAY: u8 = 0x9F;

/// The status for a tape mark.
const MARK: UnitStatus = UnitStatus(0x0D);

/// The end of a channel program whose last command does not move data. Its count stays.
const MOVED: End = End { residual: 1, ..GOOD };

/// Makes a file name for a new tape.
///
/// - `name`: a name that no other test uses.
fn blank(name: &str) -> TestFile {
    TestFile::new(name, b"")
}

/// Runs a channel program whose last command has an error, and returns the sense data.
///
/// - `bench`: the machine.
/// - `steps`: the commands.
/// - `length`: the number of sense bytes.
fn fails(bench: &Bench, steps: &[crate::support::Step], length: u16) -> Vec<u8> {
    assert!(bench.run(steps).unit.contains(UnitStatus::UNIT_CHECK));
    bench.sense(length)
}

#[test]
fn a_program_writes_and_reads_a_tape() {
    for name in ["3410", "3420", "3422", "3480", "3490", "3590", "9347"] {
        let file = blank(&format!("tape-{name}"));
        let bench = Bench::new(name, &[file.path()]);
        let program = [write(WRITE, b"first"), write(WRITE, b"the second"), control(WRITE_MARK)];
        assert_eq!(bench.run(&program), MOVED, "{name}");
        // A long block uses more than one command word.
        let parts = [write(WRITE, b"one ").chain_data(), write(WRITE, b"block")];
        assert_eq!(bench.run(&parts), GOOD);
        assert_eq!(bench.run(&[control(WRITE_MARK), control(WRITE_MARK)]), MOVED);
        assert_eq!(bench.run(&[control(REWIND), read(READ, 5), read(READ, 10)]), GOOD);
        assert_eq!(
            (bench.data(1, 5), bench.data(2, 10)),
            (b"first".to_vec(), b"the second".to_vec())
        );
        // The tape mark ends the channel program.
        let end = bench.run(&[read(READ, 10).quiet(), read(READ, 10)]);
        assert_eq!(end, End { unit: MARK, residual: 10, ..GOOD });
        let short = End { channel: ChannelStatus::INCORRECT_LENGTH, ..GOOD };
        assert_eq!(bench.run(&[read(READ, 7)]), short);
        assert_eq!(bench.data(0, 7), b"one blo");
        assert_eq!(bench.run(&[read(READ_BACKWARD, 9)]).unit, UnitStatus::COMPLETE);
        assert_eq!(bench.run(&[control(BACKWARD_FILE), control(BACKWARD_BLOCK)]), MOVED);
        assert_eq!(bench.run(&[read(READ, 10)]), GOOD);
        assert_eq!(bench.run(&[control(FORWARD_FILE), control(FORWARD_BLOCK)]), MOVED);
        assert_eq!(bench.run(&[control(FORWARD_BLOCK)]), End { unit: MARK, ..MOVED });
        assert!(bench.panel.describe().ends_with("[file 3, block 5]"));
    }
}

#[test]
fn a_reel_drive_reports_its_errors() {
    let file = blank("tape-reel");
    let bench = Bench::new("3420", &[file.path(), "ro"]);
    assert_eq!(bench.sense(2), [0, 0x4A]);
    assert_eq!(fails(&bench, &[write(WRITE, b"x")], 2), [0x80, 0x4A]);
    assert_eq!(fails(&bench, &[read(0xE4, 7)], 5), [0x80, 0x4A, 0, 0, 1]);
    // The file is empty, because the program cannot write the first tape marks.
    assert_eq!(fails(&bench, &[read(READ, 5)], 8), [0x10, 0x4A, 0, 0, 0, 0xC0, 0x03, 0x60]);
    assert_eq!(fails(&bench, &[control(BACKWARD_BLOCK)], 2), [0, 0x4A]);
    let end = bench.run(&[control(UNLOAD)]);
    assert_eq!(end.unit, UnitStatus::FAILED | UnitStatus::CONTROL_UNIT_END);
    assert_eq!(bench.sense(2), [0x40, 0x22]);
    let end = bench.run(&[control(REWIND)]);
    assert_eq!(end.unit, UnitStatus::UNIT_CHECK);
    assert_eq!(bench.panel.describe(), "*");
    // The commands for the density have no effect.
    assert_eq!(bench.run(&[control(0xC3), control(0xD3)]), MOVED);
}

#[test]
fn a_cartridge_drive_finds_a_block() {
    let file = blank("tape-locate");
    let bench = Bench::new("3490", &[file.path()]);
    for number in 0..10_u8 {
        assert_eq!(bench.run(&[write(WRITE, &[number; 100])]), GOOD);
    }
    assert_eq!(bench.run(&[read(READ_BLOCK_NUMBER, 8)]), GOOD);
    assert_eq!(bench.data(0, 8), [1, 0, 0, 10, 1, 0, 0, 10]);
    assert_eq!(bench.run(&[write(LOCATE, &[1, 0, 0, 4]), read(READ, 100)]), GOOD);
    assert_eq!(bench.data(1, 100), [4; 100]);
    // The control unit does not permit other commands after the program lost the position.
    let sense = fails(&bench, &[write(LOCATE, &[1, 0, 0, 40])], 32);
    assert_eq!((sense[0], sense[3], sense[27..31].to_vec()), (0x10, 0x44, vec![0xEC, 0, 0, 0xCC]));
    assert_eq!(fails(&bench, &[read(READ, 100)], 4)[3], 0x47);
    assert_eq!(bench.run(&[control(REWIND), read(READ, 100)]), GOOD);
}

#[test]
fn a_cartridge_drive_describes_itself() {
    let bench = Bench::new("3480", &[]);
    assert_eq!(bench.run(&[read(0xE4, 7), read(0x64, 64)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x34, 0x80, 0x31, 0x34, 0x80, 0x31]);
    assert_eq!(bench.data(1, 10), [0x34, 0x80, 0x31, 0x34, 0x80, 0x31, 0, 0, 2, 0xC0]);
    let sense = fails(&bench, &[read(READ, 5)], 24);
    assert_eq!(sense[..8], [0x40, 0x42, 0x20, 0x43, 0, 0, 0, 0x20]);
    let bench = Bench::new("3590", &[]);
    assert_eq!(bench.run(&[read(0xFA, 160)]), GOOD);
    assert_eq!(bench.data(0, 10)[4..], guest("003590"));
    assert_eq!(bench.data(0, 32)[31], 0x0C);
    assert_eq!(bench.run(&[read(0xC2, 128)]), GOOD);
}

#[test]
fn a_program_assigns_a_drive() {
    let bench = Bench::new("3490", &[]);
    let with_key = |code, function: &[u8], key| write(code, &[function, &[key; 11]].concat());
    assert_eq!(bench.run(&[with_key(0xAF, &[0x80], 7)]), GOOD);
    assert_eq!(bench.run(&[read(0x34, 12)]), GOOD);
    assert_eq!(bench.data(0, 3), [0xC0, 7, 7]);
    assert_eq!(fails(&bench, &[with_key(0xAF, &[0x80], 8)], 4)[3], 0x27);
    assert_eq!(fails(&bench, &[with_key(0xB7, &[], 8)], 4)[3], 0x27);
    assert_eq!(bench.run(&[with_key(0xB7, &[], 7), with_key(0xE3, &[0], 9)]), GOOD);
    assert_eq!(bench.run(&[with_key(0xE3, &[0x80], 9)]), GOOD);
    assert_eq!(fails(&bench, &[with_key(0xE3, &[0x80], 5)], 4)[3], 0x27);
    assert_eq!(bench.run(&[with_key(0xC7, &[], 7)]), GOOD);
    // The program can forbid the commands that only the operating system uses.
    assert_eq!(fails(&bench, &[write(0xDB, &[0x10]), with_key(0xB7, &[], 0)], 4)[3], 0x27);
    assert_eq!(bench.run(&[with_key(0xB7, &[], 0)]), GOOD);
}

#[test]
fn a_program_gets_the_messages_of_the_control_unit() {
    let file = blank("tape-messages");
    let bench = Bench::new("3490", &[file.path()]);
    let order = |operation: u8| write(0x77, &[0x18, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, operation]);
    assert_eq!(bench.run(&[order(0), read(0x3E, 9)]), GOOD);
    assert_eq!(bench.data(1, 9), [0, 9, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(bench.run(&[order(5), read(0x3E, 10)]), GOOD);
    assert_eq!(bench.data(1, 10), [0, 10, 2, 1, 0, 0, 0, 5, 0, 0]);
    assert_eq!(fails(&bench, &[order(0), control(REWIND)], 4)[3], 0x27);
    assert_eq!(fails(&bench, &[read(0x3E, 9)], 4)[3], 0x27);
    // The program can protect the tape.
    assert_eq!(bench.run(&[write(0x77, &[0x82, 0, 0x80, 0])]), GOOD);
    assert_eq!(fails(&bench, &[write(WRITE, b"x")], 4)[3], 0x30);
    assert_eq!(bench.run(&[write(0x77, &[0x83, 0, 0x80, 0]), write(WRITE, b"x")]), GOOD);
}

#[test]
fn the_display_tells_the_operator_which_tape_to_mount() {
    let bench = Bench::new("3480", &[]);
    let message = [&[0x40][..], &guest("MTAPE01S        ")].concat();
    assert_eq!(bench.run(&[write(DISPLAY, &message)]), GOOD);
    assert_eq!(bench.window.take(), ["the display shows \"MTAPE01S\""]);
    assert_eq!(bench.panel.describe(), "* display: \"MTAPE01S\"");
}

#[test]
fn the_end_of_the_tape_gives_a_warning() {
    let file = blank("tape-end");
    let bench = Bench::new("3480", &[file.path(), "maxsize=2K", "eotmargin=1K", "strictsize=1"]);
    assert_eq!(bench.run(&[write(WRITE, &[1; 1000]).quiet()]), GOOD);
    assert_eq!(bench.run(&[write(WRITE, &[1; 900])]), ends(MARK));
    assert_eq!(fails(&bench, &[write(WRITE, &[1; 900])], 4)[3], 0x38);
    assert_eq!(bench.run(&[control(WRITE_MARK)]), End { unit: MARK, ..MOVED });
}

#[test]
fn a_loader_supplies_the_next_tape() {
    let tapes = [blank("tape-one.aws"), blank("tape-two.aws")];
    for (number, tape) in (1..).zip(&tapes) {
        let bench = Bench::new("3480", &[tape.path()]);
        assert_eq!(bench.run(&[write(WRITE, &[number; 20])]), GOOD);
    }
    let list = format!("* ro\n\"{}\"\nabsent\n{}\n", tapes[0].path(), tapes[1].path());
    let list = TestFile::new("tape-list", list.as_bytes());
    let bench = Bench::new("3480", &[&format!("@{}", list.path())]);
    assert_eq!(bench.run(&[read(READ, 20)]), GOOD);
    assert_eq!(bench.data(0, 20), [1; 20]);
    assert!(bench.run(&[control(UNLOAD)]).unit.contains(UnitStatus::UNIT_CHECK));
    assert_eq!(bench.status(), ends(UnitStatus::DEVICE_END));
    assert_eq!(bench.run(&[read(READ, 20)]), GOOD);
    assert_eq!(bench.data(0, 20), [2; 20]);
    bench.run(&[control(UNLOAD)]);
    assert!(bench.panel.describe().starts_with("* [0 more tapes]"));
    assert!(Bench::configure("3480", &["@absent"]).is_err());
}

#[test]
fn a_program_erases_a_tape() {
    let file = blank("tape-erase");
    let bench = Bench::new("3480", &[file.path()]);
    assert_eq!(bench.run(&[write(WRITE, b"stay"), write(WRITE, b"go")]), GOOD);
    assert_eq!(bench.run(&[control(REWIND), control(FORWARD_BLOCK)]), MOVED);
    assert_eq!(fails(&bench, &[control(0x97)], 4)[3], 0x27);
    assert_eq!(bench.run(&[control(0x17), control(0x97)]), MOVED);
    assert_eq!(fs::metadata(file.path()).unwrap().len(), 10);
}
