// SPDX-License-Identifier: QPL-1.0

//! Tests of the console typewriters.

use hh_channel::{ChannelStatus, UnitStatus};
use hh_controllers::PanelError;

use crate::support::{Bench, End, GOOD, control, ends, guest, read, write};

#[test]
fn a_program_writes_to_the_window() {
    let bench = Bench::new("1052-C", &[]);
    let steps = [write(0x09, &guest("IEA101A SPECIFY")), control(0x0B), write(0x01, &guest("x"))];
    assert_eq!(bench.run(&steps), GOOD);
    assert_eq!(bench.window.take(), ["IEA101A SPECIFY", "!", "x"]);
    assert_eq!(bench.run(&[read(0xE4, 7)]), GOOD);
    assert_eq!(bench.data(0, 7), [0xFF, 0x10, 0x52, 0x00, 0x10, 0x52, 0x00]);
    assert_eq!(bench.run(&[read(0x02, 1)]).unit, UnitStatus::FAILED);
    assert_eq!(bench.sense(1), [0x80]);
}

#[test]
fn a_line_of_the_operator_causes_attention() {
    let bench = Bench::new("3215-c", &["/", "noprompt"]);
    assert_eq!(bench.panel.command_prefix(), Some("/"));
    bench.panel.enter("d t").unwrap();
    assert_eq!(bench.panel.enter("d u"), Err(PanelError::Busy));
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
    let end = bench.run(&[read(0x0A, 130)]);
    assert_eq!(end, End { channel: ChannelStatus::INCORRECT_LENGTH, residual: 127, ..GOOD });
    assert_eq!(bench.data(0, 3), guest("d u"));
    assert!(bench.window.take().is_empty());
}

#[test]
fn a_program_can_wait_for_the_operator() {
    let bench = Bench::new("1052-C", &[]);
    bench.start(&[read(0x0A, 10).quiet()]);
    bench.window.wait();
    assert_eq!(bench.window.take(), ["?"]);
    bench.panel.enter("yes").unwrap();
    assert_eq!(bench.status(), End { residual: 7, ..GOOD });
    assert_eq!(bench.data(0, 3), guest("yes"));

    bench.start(&[read(0x0A, 10).quiet()]);
    bench.window.wait();
    bench.halt();
    bench.status();
    // The line that comes later is not for the command that ended.
    bench.panel.enter("late").unwrap();
    assert_eq!(bench.status(), ends(UnitStatus::ATTENTION));
}
