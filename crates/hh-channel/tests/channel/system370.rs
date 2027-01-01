// SPDX-License-Identifier: QPL-1.0

//! Tests of the functions of S/370.

use hh_channel::{Answer, ChannelMode, ChannelStatus, Outcome, Request, StatusFlags, UnitStatus};

use crate::support::{Bench, DEVICE, PROGRAM, code};

/// A request for the channel program at [`PROGRAM`], in format 0.
const REQUEST: Request = Request {
    parameter: 0,
    flags: hh_channel::RequestFlags(0),
    program: PROGRAM,
    priority: 0,
    unit_priority: 0,
};

/// Makes a machine with a channel program that has one command.
///
/// - `command`: the command word, in format 0.
fn bench(command: u64) -> Bench {
    let bench = Bench::new(ChannelMode::System370);
    bench.store(PROGRAM, command);
    bench
}

/// Waits until no channel program runs.
fn wait_until_idle(bench: &Bench) {
    while bench.channels.is_busy() {
        std::thread::yield_now();
    }
}

#[test]
fn the_program_gets_the_status_one_time() {
    let bench = bench(0x0200_2000_2000_0004);
    bench.medium.lock().unwrap().record = vec![1, 2];
    assert_eq!(bench.subchannel.start_io(&REQUEST, true), Answer::Accepted);
    wait_until_idle(&bench);
    assert!(bench.subchannel.has_status());
    let answer = bench.subchannel.test_io();
    let Answer::Status(status) = answer else { panic!("{answer:?}") };
    assert_eq!((status.unit, status.count), (UnitStatus::COMPLETE, 2));
    assert_eq!(status.to_channel_status(), [0, 0, 0x10, 8, 0x0C, 0, 0, 2]);
    assert_eq!(bench.subchannel.test_io(), Answer::Accepted);
    assert_eq!(bench.channels.pending_classes(), 0);
}

#[test]
fn a_device_that_runs_can_only_stop() {
    let bench = bench(u64::from(code::WAIT) << 56 | 0x2000_2000_0004);
    assert_eq!(bench.subchannel.start_io(&REQUEST, false), Answer::Accepted);
    assert_eq!(bench.subchannel.test_io(), Answer::Busy);
    assert_eq!(bench.subchannel.start_io(&REQUEST, false), Answer::Busy);
    assert_eq!(bench.subchannel.resume_io(), Answer::Busy);
    assert_eq!(bench.subchannel.halt_io(), Answer::Stopping);
    wait_until_idle(&bench);
    // The status is pending. Thus the device already stopped.
    assert_eq!(bench.subchannel.halt_io(), Answer::Accepted);
    let status = bench.status().status;
    assert!(status.flags.contains(StatusFlags::HALT));
    assert_eq!(status.unit, UnitStatus::default());
}

#[test]
fn an_error_in_the_first_command_causes_no_interruption() {
    let bench = bench(0);
    let answer = bench.subchannel.start_io(&REQUEST, true);
    let Answer::Status(status) = answer else { panic!("{answer:?}") };
    assert_eq!((status.channel, status.address), (ChannelStatus::PROGRAM_CHECK, PROGRAM + 8));
    assert!(!bench.channels.is_busy());
    assert_eq!(bench.channels.pending_classes(), 0);
    // The fast start does not examine the command. The error then causes an interruption.
    assert_eq!(bench.subchannel.start_io(&REQUEST, false), Answer::Accepted);
    assert_eq!(bench.status().status.channel, ChannelStatus::PROGRAM_CHECK);
}

#[test]
fn a_channel_has_the_devices_with_its_number() {
    let bench = bench(0);
    let [channel, _] = DEVICE.to_be_bytes();
    assert_eq!(bench.channels.channel(0, channel).len(), 1);
    assert!(bench.channels.channel(0, channel + 1).is_empty());
    assert!(bench.channels.channel(1, channel).is_empty());
    assert!(bench.channels.detach(0, DEVICE));
    assert!(bench.channels.channel(0, channel).is_empty());
    assert_eq!(bench.subchannel.test_io(), Answer::NotOperational);
}

#[test]
fn a_cpu_gets_only_the_interruptions_of_its_channel_set() {
    let bench = bench(0);
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::Accepted);
    assert!(bench.channels.accept_interruption(u32::MAX, Some(1)).is_none());
    assert!(bench.channels.accept_interruption(u32::MAX, Some(0)).is_some());
}
