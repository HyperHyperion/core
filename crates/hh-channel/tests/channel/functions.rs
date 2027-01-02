// SPDX-License-Identifier: QPL-1.0

//! Tests of the functions that the program requests for a subchannel, and of the queue of
//! interruptions.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::support::{Bench, DEVICE, PROGRAM, code};
use hh_channel::{
    Answer, ChannelMode, ControlUnit, DeviceLine, Outcome, PathFlags, Request, RequestFlags,
    StatusFlags, SubchannelId, UnitStatus,
};

/// The flag that asks for a command chain.
const CHAIN_COMMAND: u8 = 0x40;
/// The flag that suspends the channel program.
const SUSPEND: u8 = 0x02;

/// Makes a machine, and starts a channel program that waits.
fn waiting() -> Bench {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.program(&[(code::WAIT, 0, 1, 0x3000)]);
    start_to_wait(&bench);
    bench
}

/// Starts the channel program, and waits until the device has a command.
///
/// - `bench`: the machine.
fn start_to_wait(bench: &Bench) {
    assert_eq!(bench.start(RequestFlags(0)), Outcome::Accepted);
    let end = Instant::now() + Duration::from_secs(20);
    while bench.medium.lock().unwrap().commands.is_empty() {
        assert!(Instant::now() < end, "the channel program did not start");
        std::thread::yield_now();
    }
}

#[test]
fn a_subchannel_must_be_enabled() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.modify(PathFlags(0), 0);
    assert_eq!(bench.start(RequestFlags(0)), Outcome::NotOperational);
    assert_eq!(bench.subchannel.halt(), Outcome::NotOperational);
    assert_eq!(bench.subchannel.clear(), Outcome::NotOperational);
    assert_eq!(bench.subchannel.test(), (Outcome::NotOperational, None));
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::NotOperational);
    // S/370 has no function to enable a device.
    bench.channels.set_mode(ChannelMode::System370);
    bench.program(&[(code::CONTROL, 0, 1, 0)]);
    assert_eq!(bench.start(RequestFlags(0)), Outcome::Accepted);
    // The class is the channel of the device.
    assert_eq!(bench.interruption().class, (DEVICE >> 8) as u8);
}

#[test]
fn a_busy_subchannel_accepts_only_halt_and_clear() {
    let bench = waiting();
    let subchannel = &bench.subchannel;
    assert_eq!(bench.start(RequestFlags(0)), Outcome::Busy);
    assert_eq!(subchannel.resume(), Outcome::Busy);
    assert_eq!(subchannel.cancel(), Outcome::Busy);
    assert_eq!(subchannel.modify(&subchannel.store().0), Outcome::Busy);
    assert_eq!(subchannel.test().0, Outcome::StatusPending);
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::Busy);
    assert_eq!(subchannel.halt(), Outcome::Accepted);
    let status = bench.status().status;
    assert_eq!(status.flags.0, 0x0080_6001);
    assert_eq!(subchannel.store().1.flags.0, 0x0080_0000);
    assert_eq!(bench.medium.lock().unwrap().programs, (1, 1));
}

#[test]
fn the_clear_function_removes_all_status() {
    let bench = waiting();
    assert_eq!(bench.subchannel.clear(), Outcome::Accepted);
    let status = bench.status().status;
    assert_eq!(status.flags, StatusFlags::CLEAR | StatusFlags::PENDING);
    assert_eq!((status.address, status.count), (0, 0));
    // It also operates if there is no channel program.
    assert_eq!(bench.subchannel.clear(), Outcome::Accepted);
    assert_eq!(bench.status().status.flags, StatusFlags::CLEAR | StatusFlags::PENDING);
}

#[test]
fn the_halt_function_without_a_program_gives_a_status() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    assert_eq!(bench.subchannel.halt(), Outcome::Accepted);
    assert_eq!(bench.subchannel.halt(), Outcome::StatusPending);
    assert_eq!(bench.status().status.flags, StatusFlags::HALT | StatusFlags::PENDING);
}

#[test]
fn a_device_can_give_a_status_after_the_halt_function() {
    let halted = UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION;
    let bench = Bench::with_halt_status(ChannelMode::ZArchitecture, Some(halted));
    bench.program(&[(code::WAIT, CHAIN_COMMAND | 0x20, 1, 0x3000), (code::READ, 0, 5, 0x3000)]);
    start_to_wait(&bench);
    assert_eq!(bench.subchannel.halt(), Outcome::Accepted);
    let status = bench.status().status;
    // The second command did not start, but it has the status.
    assert_eq!((status.unit, status.address, status.count), (halted, PROGRAM + 16, 5));
    assert!(status.flags.contains(StatusFlags::HALT | StatusFlags::PRIMARY | StatusFlags::ALERT));
    assert!(!status.flags.contains(StatusFlags::HALT_PENDING));
    assert_eq!(bench.medium.lock().unwrap().commands.len(), 1);
    // The clear function gives no status.
    bench.medium.lock().unwrap().commands.clear();
    start_to_wait(&bench);
    assert_eq!(bench.subchannel.clear(), Outcome::Accepted);
    assert_eq!(bench.status().status.unit, UnitStatus::default());
}

#[test]
fn a_program_must_test_the_subchannel_before_it_starts_the_next_program() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.program(&[(code::CONTROL, 0, 1, 0)]);
    bench.start(RequestFlags(0));
    let interruption = bench.interruption();
    assert_eq!(bench.start(RequestFlags(0)), Outcome::StatusPending);
    assert!(bench.channels.accept_interruption(u32::MAX, None).is_none());
    assert_eq!(interruption.subchannel.test().0, Outcome::Accepted);
    assert_eq!(interruption.subchannel.test().0, Outcome::StatusPending);
    assert_eq!(bench.start(RequestFlags(0)), Outcome::Accepted);
}

#[test]
fn a_suspended_program_continues_at_the_same_command() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.medium.lock().unwrap().record = vec![7];
    for (option, flags) in [(0, 0x0880_4029), (RequestFlags::QUIET_SUSPEND.0, 0x0888_4020)] {
        let commands = [(code::CONTROL, CHAIN_COMMAND, 1, 0), (code::READ, SUSPEND, 1, 0x3000)];
        bench.program(&commands);
        bench.start(RequestFlags::SUSPEND | RequestFlags(option));
        let end = Instant::now() + Duration::from_secs(20);
        while !bench.subchannel.store().1.flags.contains(StatusFlags::SUSPENDED) {
            assert!(Instant::now() < end, "the channel program did not suspend itself");
            std::thread::yield_now();
        }
        let status = bench.subchannel.store().1;
        assert_eq!((status.flags.0, status.address), (flags, PROGRAM + 16));
        if option == 0 {
            assert_eq!(bench.subchannel.resume(), Outcome::StatusPending);
            assert_eq!(bench.status().status.flags.0, flags);
        }
        // The program must remove the flag before it resumes.
        bench.program(&[commands[0], (code::READ, 0, 1, 0x3000)]);
        assert_eq!(bench.subchannel.resume(), Outcome::Accepted);
        let status = bench.status().status;
        assert_eq!((status.flags.0 & 0xFFFF, status.address), (0x4007, PROGRAM + 16));
    }
    assert_eq!(bench.read(0x3000, 1), [7]);
    assert_eq!(bench.medium.lock().unwrap().programs, (4, 4));
}

#[test]
fn a_suspended_program_can_be_halted() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.program(&[(code::READ, SUSPEND, 1, 0x3000)]);
    bench.start(RequestFlags::SUSPEND);
    assert!(bench.status().status.flags.contains(StatusFlags::SUSPENDED));
    assert_eq!(bench.subchannel.halt(), Outcome::Accepted);
    assert_eq!(bench.status().status.flags.0, 0x0880_6021);
    assert_eq!(bench.subchannel.store().1.flags.0, 0x0880_0000);
}

#[test]
fn a_device_can_ask_for_attention() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::Accepted);
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::Busy);
    let status = bench.status().status;
    assert_eq!(status.unit, UnitStatus::ATTENTION);
    assert_eq!(status.flags, StatusFlags::ALERT | StatusFlags::PENDING);
    assert!(bench.channels.detach(0, DEVICE));
    assert!(!bench.channels.detach(0, DEVICE));
    assert_eq!(bench.line.present(UnitStatus::ATTENTION), Outcome::NotOperational);
}

#[test]
fn a_reset_ends_a_program_without_status() {
    let bench = waiting();
    bench.channels.reset();
    assert_eq!(bench.channels.pending_classes(), 0);
    assert!(!bench.subchannel.store().0.flags.contains(PathFlags::ENABLED));
    // The device can do the next program, and it gives only one status.
    bench.modify(PathFlags::ENABLED, 0);
    bench.program(&[(code::CONTROL, 0, 1, 0)]);
    bench.start(RequestFlags(0));
    assert_eq!(bench.status().status.unit, UnitStatus::COMPLETE);
    assert_eq!(bench.subchannel.test().0, Outcome::StatusPending);
    assert!(bench.channels.reset_path((DEVICE >> 8) as u8));
    assert!(!bench.channels.reset_path(0xEE));
}

#[test]
fn the_subclass_mask_selects_the_interruption() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.modify(PathFlags(0x0080 | 3 << 11), 0);
    bench.line.present(UnitStatus::ATTENTION);
    assert_eq!(bench.channels.pending_classes(), 0x1000_0000);
    assert!(bench.channels.accept_interruption(!0x1000_0000, None).is_none());
    let interruption = bench.channels.accept_interruption(0x1000_0000, None).unwrap();
    assert_eq!(interruption.class, 3);
    assert_eq!(bench.channels.pending_classes(), 0);
}

#[test]
fn many_devices_operate_at_the_same_time() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    let mut subchannels = vec![Arc::clone(&bench.subchannel)];
    for device in 0x0200..0x0220 {
        let subchannel = bench
            .channels
            .attach(0, device, &DeviceLine::default(), Box::new(Quick::default()))
            .unwrap();
        let (mut path, _) = subchannel.store();
        path.flags |= PathFlags::ENABLED;
        subchannel.modify(&path);
        subchannels.push(subchannel);
    }
    bench.program(&[(code::CONTROL, 0, 1, 0)]);
    for round in 0..50 {
        for subchannel in &subchannels {
            let request = Request {
                parameter: round,
                flags: RequestFlags::FORMAT_1 | RequestFlags::PATHS,
                program: PROGRAM,
                ..Request::default()
            };
            assert_eq!(subchannel.start(&request), Outcome::Accepted);
        }
        for _ in &subchannels {
            let interruption = bench.interruption();
            assert_eq!(interruption.parameter, round);
            assert_eq!(interruption.subchannel.test().0, Outcome::Accepted);
        }
    }
    let id = SubchannelId { set: 0, number: 5 };
    assert_eq!(bench.channels.subchannel(id).unwrap().device(), 0x0204);
    assert_eq!(SubchannelId::from_word(id.word()), Some(id));
    assert_eq!(SubchannelId::from_word(5), None);
}

#[test]
fn the_operator_can_exchange_the_medium_of_an_idle_device() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    let exchange = |device| {
        bench.channels.exchange(0, device, &DeviceLine::default(), |unit| {
            unit.replace(Box::new(Quick::default())).is_some()
        })
    };
    assert_eq!(exchange(DEVICE + 1), None);
    assert_eq!(exchange(DEVICE), Some(true));
    // The program does not enable the subchannel again.
    bench.program(&[(code::WAIT, 0, 1, 0x3000)]);
    assert_eq!(bench.start(RequestFlags(0)), Outcome::Accepted);
    bench.interruption();
    // The program did not test the subchannel.
    assert_eq!(exchange(DEVICE), None);
    assert_eq!(bench.subchannel.test().0, Outcome::Accepted);
    // The host thread of the channel program can need some more time to end.
    let end = Instant::now() + Duration::from_secs(20);
    while exchange(DEVICE).is_none() {
        assert!(Instant::now() < end, "the device stays busy");
        std::thread::yield_now();
    }

    let bench = waiting();
    let line = DeviceLine::default();
    assert_eq!(bench.channels.exchange(0, DEVICE, &line, |_| ()), None);
    bench.subchannel.halt();
}

/// A device that completes each command.
struct Quick(hh_channel::Sense);

impl Default for Quick {
    fn default() -> Self {
        Self(hh_channel::Sense::new(1))
    }
}

impl ControlUnit for Quick {
    fn sense(&mut self) -> &mut hh_channel::Sense {
        &mut self.0
    }

    fn execute(
        &mut self,
        _: &hh_channel::Command,
        data: &mut hh_channel::Transfer<'_>,
    ) -> UnitStatus {
        data.ignore_rest();
        UnitStatus::COMPLETE
    }
}

#[test]
fn a_program_can_use_only_the_paths_of_the_device() {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.program(&[(code::CONTROL, 0, 1, 0)]);
    let request = |paths| Request {
        flags: RequestFlags::FORMAT_1 | RequestFlags(paths),
        program: PROGRAM,
        ..Request::default()
    };
    assert_eq!(bench.subchannel.start(&request(0x4000)), Outcome::NotOperational);
    assert_eq!(bench.subchannel.start(&request(0xC000)), Outcome::Accepted);
    bench.status();
    let (path, _) = bench.subchannel.store();
    assert_eq!((path.logical_paths, path.last_path), (0xC0, 0x80));
}

#[test]
fn a_line_resets_its_device() {
    let bench = Bench::new(ChannelMode::System370);
    assert_eq!(bench.subchannel.halt_io().condition_code(), 1);
    let count = Arc::new(AtomicU32::new(0));
    bench.line.on_reset({
        let count = Arc::clone(&count);
        move || _ = count.fetch_add(1, Ordering::Relaxed)
    });
    // A device with this function gets each halt function, and not only when it runs a program.
    assert_eq!(bench.subchannel.halt_io(), Answer::Stopping);
    assert_eq!(bench.subchannel.clear(), Outcome::Accepted);
    bench.channels.detach(0, DEVICE);
    assert_eq!(count.load(Ordering::Relaxed), 3);
}
