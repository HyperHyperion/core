// SPDX-License-Identifier: QPL-1.0

//! Measures the speed of the channel subsystem with a synthetic device.

use std::sync::Arc;
use std::time::Instant;

use hh_channel::{
    ChannelMode, ChannelSubsystem, Command, ControlUnit, DeviceLine, PathFlags, Request,
    RequestFlags, Sense, Subchannel, Transfer, UnitStatus,
};
use hh_storage::{MainStorage, PAGE_SIZE};

/// The address of the channel programs.
const PROGRAM: u32 = 0x1000;
/// The address of the data.
const DATA: u32 = 0x10_0000;

/// A device that reads and writes the same record again and again.
struct Unit {
    sense: Sense,
    record: Vec<u8>,
}

impl ControlUnit for Unit {
    fn sense(&mut self) -> &mut Sense {
        &mut self.sense
    }

    fn execute(&mut self, command: &Command, data: &mut Transfer<'_>) -> UnitStatus {
        if command.code == 1 {
            data.take(&mut self.record);
        } else {
            data.put(&self.record);
        }
        UnitStatus::COMPLETE
    }
}

/// Runs a channel program many times, and shows the time for one.
///
/// - `name`: the name of the measurement.
/// - `channels`: the channel subsystem.
/// - `subchannel`: the device.
/// - `bytes`: the number of bytes that the program moves.
fn measure(name: &str, channels: &ChannelSubsystem, subchannel: &Arc<Subchannel>, bytes: u64) {
    const COUNT: u32 = 2_000;
    let request = Request {
        flags: RequestFlags::FORMAT_1 | RequestFlags::PATHS,
        program: PROGRAM,
        ..Request::default()
    };
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..COUNT {
                subchannel.start(&request);
                while channels.accept_interruption(u32::MAX, None).is_none() {
                    std::hint::spin_loop();
                }
                let response = subchannel.test().1.expect("the subchannel has a status");
                assert!(response.status.channel.is_empty(), "{:?}", response.status);
            }
            start.elapsed() / COUNT
        })
        .min()
        .expect("there are five measurements");
    let speed = bytes as f64 / best.as_secs_f64() / 1e9;
    println!("{name:44} {:8} ns {speed:6.1} GB/s", best.as_nanos());
}

fn main() {
    const LENGTH: u32 = 56_664;
    let storage = Arc::new(MainStorage::new(1024 * PAGE_SIZE).expect("the size is valid"));
    let channels = ChannelSubsystem::new(Arc::clone(&storage), ChannelMode::ZArchitecture);
    let record = vec![5; LENGTH as usize];
    let subchannel = channels
        .attach(0, 0x190, &DeviceLine::default(), Box::new(Unit { sense: Sense::new(1), record }))
        .expect("the subchannel set has space");
    let (mut path, _) = subchannel.store();
    path.flags |= PathFlags::ENABLED;
    subchannel.modify(&path);
    let store = |index: u32, code: u8, flags: u8, count: u32, address: u32| {
        let first = u32::from_be_bytes([code, flags, 0, 0]) | count;
        let word = u64::from(first) << 32 | u64::from(address);
        storage.store(u64::from(PROGRAM + 8 * index), word).expect("the address is valid");
    };
    store(0, 0x03, 0x20, 1, 0);
    measure("1 command without data", &channels, &subchannel, 0);
    (0..1000).for_each(|index| store(index, 0x03, 0x40, 1, 0));
    store(1000, 0x03, 0x20, 1, 0);
    measure("1001 commands without data", &channels, &subchannel, 0);
    for (name, code) in [("read", 2), ("write", 1)] {
        store(0, code, 0, LENGTH, DATA);
        measure(&format!("{name} a track"), &channels, &subchannel, u64::from(LENGTH));
        (0..1000).for_each(|index| store(index, code, 0x60, 80, DATA + 80 * index));
        store(1000, code, 0x20, 80, DATA);
        let bytes = 80 * 1001;
        measure(&format!("{name} 1001 records of 80 bytes"), &channels, &subchannel, bytes);
    }
}
