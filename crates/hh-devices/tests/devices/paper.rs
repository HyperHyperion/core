// SPDX-License-Identifier: QPL-1.0

//! Tests of the line printer and of its carriage.

use hh_devices::carriage::Carriage;
use hh_devices::output::Output;
use hh_devices::printer::{Movement, Passed, Printer, PrinterError, PrinterModel};
use hh_text::CodePage;

use crate::{Folder, guest};
use Movement::{Skip, Space};

/// Makes a printer that writes to the file `paper`.
///
/// - `folder`: the folder of the file.
/// - `model`: the type of the printer.
/// - `carriage`: the carriage control.
fn printer(folder: &Folder, model: PrinterModel, carriage: Carriage) -> Printer {
    let output = Output::file(&folder.path("paper"), false).unwrap();
    Printer::new(model, output, carriage, false, <&CodePage>::default())
}

#[test]
fn a_line_moves_the_paper_after_the_text() {
    let folder = Folder::new("lines");
    let mut printer = printer(&folder, PrinterModel::Ibm1403, Carriage::default());
    for (text, movement) in
        [("one  ", Space(1)), ("two", Space(0)), ("___", Space(3)), ("x", Skip(2))]
    {
        assert_eq!(printer.print(&guest(text), movement), Ok(Passed::default()));
    }
    // Channel 2 is at line 7.
    assert_eq!(printer.line(), 7);
    assert_eq!(folder.text("paper"), "one\ntwo\r___\n\n\nx\n\n");
}

#[test]
fn a_skip_goes_to_the_next_page_if_necessary() {
    let folder = Folder::new("skip");
    let mut printer = printer(&folder, PrinterModel::Ibm3211, Carriage::default());
    // A skip without a line before it does not move the paper if it is at the channel.
    printer.move_paper(Skip(1)).unwrap();
    assert_eq!(folder.text("paper"), "");
    printer.print(&guest("a"), Skip(1)).unwrap();
    printer.print(&guest("b"), Space(0)).unwrap();
    printer.move_paper(Skip(1)).unwrap();
    printer.move_paper(Skip(1)).unwrap();
    assert_eq!(folder.text("paper"), "a\x0Cb\r\x0C");
    printer.change_characters();
    printer.move_paper(Skip(2)).unwrap();
    assert_eq!(folder.text("paper"), "a\x0Cb\r\x0C\x0C\n\n\n\n\n\n");
}

#[test]
fn the_printer_reports_channels_9_and_12() {
    let folder = Folder::new("passed");
    let mut printer = printer(&folder, PrinterModel::Ibm1403, Carriage::default());
    printer.move_paper(Skip(12)).unwrap();
    let passed = |channel_9, channel_12| Ok(Passed { channel_9, channel_12 });
    assert_eq!(printer.move_paper(Space(1)), passed(false, false));
    assert_eq!(printer.move_paper(Space(1)), passed(true, false));
    assert_eq!(printer.move_paper(Space(3)), passed(false, false));
    assert_eq!(printer.move_paper(Space(1)), passed(false, false));
    assert_eq!(printer.line(), 1);
    printer.move_paper(Skip(11)).unwrap();
    for _ in 0..2 {
        printer.move_paper(Space(2)).unwrap();
    }
    assert_eq!(printer.line(), 59);
    assert_eq!(printer.move_paper(Space(3)), passed(false, true));
}

#[test]
fn a_skip_to_a_channel_that_does_not_exist_is_an_error() {
    let folder = Folder::new("channel");
    let form = || Carriage::named("hardware").unwrap();
    let mut old = printer(&folder, PrinterModel::Ibm1403, form());
    assert_eq!(old.move_paper(Skip(5)), Err(PrinterError::NoChannel));
    assert!(!old.is_ready());
    let mut new = printer(&folder, PrinterModel::Ibm3203, form());
    new.move_paper(Space(2)).unwrap();
    assert_eq!(new.move_paper(Skip(5)), Err(PrinterError::NoChannel));
    assert!(new.is_ready());
    // The paper moves to line 1 two times.
    assert_eq!(folder.text("paper").len(), 2 * 66);
}

#[test]
fn the_index_moves_the_line_to_the_side() {
    let folder = Folder::new("index");
    for (model, index, expected) in [
        (PrinterModel::Ibm3211, 4, "   abc\n"),
        (PrinterModel::Ibm3211, -2, "c\n"),
        (PrinterModel::Ibm3211, -31, "\n"),
        (PrinterModel::Ibm3203, 4, "abc\n"),
    ] {
        let mut carriage = Carriage::default();
        carriage.index = index;
        let mut printer = printer(&folder, model, carriage);
        printer.print(&guest("abc"), Space(1)).unwrap();
        assert_eq!(folder.text("paper"), expected);
        printer.print(&guest(&"x".repeat(200)), Space(1)).unwrap();
    }
}

#[test]
fn a_printer_can_fold_lowercase_letters() {
    let folder = Folder::new("fold");
    let mut printer = printer(&folder, PrinterModel::Ibm3211, Carriage::default());
    printer.folds = true;
    // A character that the host does not have becomes a blank.
    printer.print(&[&guest("Text"), &[0][..], &guest("z")].concat(), Space(1)).unwrap();
    assert_eq!(folder.text("paper"), "TEXT Z\n");
    assert_eq!(printer.line_buffer()[..4], guest("Text"));
}

#[test]
fn text_describes_the_carriage() {
    let legacy = Carriage::named("LEGACY").unwrap();
    assert_eq!(legacy, Carriage::default());
    assert_eq!(Carriage::from_buffer("66010713192531374363495561", 0), Ok(legacy.clone()));
    let text = "1:1,2:7,3:13,4:19,5:25,6:31,7:37,8:43,9:63,10:49,11:55,12:61";
    assert_eq!(Carriage::from_buffer(text, 66), Ok(legacy.clone()));
    let text = "(1=1,7=2,13=(3),19=4,25=5,31=6,37=7,43=8,49=10,55=11,61=12,63=9)";
    assert_eq!(Carriage::from_tape(text), Ok(legacy));
    let tape = Carriage::from_tape("(1=(1,12),66=(1))").unwrap();
    assert!(tape.is_stop(1, 1) && tape.is_stop(1, 12) && tape.is_stop(66, 1));
    assert_eq!(tape.next_stop(1, 1), Some(66));
    assert_eq!(tape.next_stop(66, 12), Some(1));
    assert_eq!(tape.next_stop(1, 2), None);
}

#[test]
fn incorrect_descriptions_are_errors() {
    for tape in ["", "none", "(1)", "(1=)", "(0=1)", "(1=13)", "(1=(1,2)", "(1=(1)2=1)", "(257=1)"]
    {
        assert!(Carriage::from_tape(tape).is_err(), "{tape}");
    }
    for buffer in ["", "none", "13:1", "1:67", "1:1,2:1", "1:", "00010713192531374363495561", "1é"]
    {
        assert!(Carriage::from_buffer(buffer, 66).is_err(), "{buffer}");
    }
    let mut short = Carriage::default();
    short.lines = 60;
    assert!(short.check(true).is_err());
    assert!(Carriage::default().check(false).is_ok());
    let many = (1..=31).map(|line| format!("{line}=1")).collect::<Vec<_>>().join(",");
    let many = Carriage::from_tape(&format!("({many})")).unwrap();
    assert!(many.check(true).is_ok());
    assert!(many.check(false).is_err());
}

#[test]
fn a_program_can_load_the_carriage() {
    // Five lines, 8 in each inch, with an index of 3 to the left.
    let bytes = [0xC3, 0x11, 0x00, 0x09, 0x00, 0x1C];
    let mut rest = bytes.iter().copied().chain([0xFF]);
    let carriage = Carriage::load(256, || rest.next()).unwrap();
    assert_eq!((carriage.lines, carriage.lines_per_inch, carriage.index), (5, 8, -3));
    assert!(carriage.is_stop(1, 1) && carriage.is_stop(3, 9) && carriage.is_stop(5, 12));
    assert_eq!(carriage.to_buffer(), bytes);
    assert_eq!(rest.next(), Some(0xFF));

    let no_end = [0; 300];
    let many_stops = [[1; 31].as_slice(), &[0x10]].concat();
    for incorrect in [&[0x21, 0x10][..], &[0x01, 0x0D, 0x10], &[0x01], &[], &no_end, &many_stops] {
        let mut bytes = incorrect.iter().copied();
        assert_eq!(Carriage::load(256, || bytes.next()), None, "{incorrect:?}");
    }
}
