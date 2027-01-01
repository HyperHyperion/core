// SPDX-License-Identifier: QPL-1.0

//! Tests of channel programs: chains, addresses, checks and lengths.

use crate::support::{Bench, PARAMETER, PROGRAM, code};
use hh_channel::{
    ChannelMode, ChannelStatus, PathControl, PathFlags, RequestFlags, Response, UnitStatus,
};
use hh_storage::{KeyBlock, StorageKey};

/// The data area of the tests.
const DATA: u32 = 0x3000;
/// No options in the request.
const NONE: RequestFlags = RequestFlags(0);

const CHAIN_DATA: u8 = 0x80;
const CHAIN_COMMAND: u8 = 0x40;
const QUIET: u8 = 0x20;
const SKIP: u8 = 0x10;
const INTERRUPT: u8 = 0x08;
const INDIRECT: u8 = 0x04;
const MODIFIED: u8 = 0x01;

/// Makes a machine with z/Architecture channels and a record for the read commands.
///
/// - `length`: the number of bytes in the record. Byte `n` contains `n + 1`.
fn bench(length: u8) -> Bench {
    let bench = Bench::new(ChannelMode::ZArchitecture);
    bench.medium.lock().unwrap().record = (1..=length).collect();
    bench
}

/// Returns the parts of a status that most tests examine: the status of the device and of the
/// channel, the residual count, and the number of commands that the channel used.
///
/// - `response`: the status.
fn summary(response: &Response) -> (u8, u8, u16, u32) {
    let status = response.status;
    (status.unit.0, status.channel.0, status.count, status.address.wrapping_sub(PROGRAM) / 8)
}

/// The status of a command without an error.
const GOOD: u8 = UnitStatus::COMPLETE.0;

#[test]
fn a_read_command_stores_the_record_and_causes_an_interruption() {
    let bench = bench(5);
    bench.program(&[(code::READ, 0, 5, DATA)]);
    bench.start(NONE);
    let interruption = bench.interruption();
    assert_eq!(interruption.parameter, PARAMETER);
    let response = interruption.subchannel.test().1.unwrap();
    assert_eq!(summary(&response), (GOOD, 0, 0, 1));
    assert_eq!(response.status.flags.0, 0x0080_4007);
    assert_eq!(bench.read(u64::from(DATA), 6), [1, 2, 3, 4, 5, 0]);
    let key = bench.storage.keys().get(u64::from(DATA), KeyBlock::FourK);
    assert_eq!(key.bits(), StorageKey::REFERENCE | StorageKey::CHANGE);
    assert_eq!(bench.medium.lock().unwrap().programs, (1, 1));
}

#[test]
fn an_incorrect_length_is_an_error_unless_the_command_permits_it() {
    let bench = bench(5);
    const LENGTH: u8 = ChannelStatus::INCORRECT_LENGTH.0;
    for (flags, count, expected) in [
        (0, 8, (GOOD, LENGTH, 3, 1)),
        (QUIET, 8, (GOOD, 0, 3, 1)),
        (0, 3, (GOOD, LENGTH, 0, 1)),
        (QUIET, 3, (GOOD, 0, 0, 1)),
        // The error ends the chain.
        (CHAIN_COMMAND, 8, (GOOD, LENGTH, 3, 1)),
    ] {
        let commands = [(code::READ, flags, count, DATA), (code::READ, 0, 5, DATA)];
        assert_eq!(summary(&bench.run(NONE, &commands)), expected, "{flags:X} {count}");
    }
}

#[test]
fn a_data_chain_divides_one_record() {
    for read in [code::READ, code::READ_PARTS] {
        let bench = bench(10);
        let commands = [
            (read, CHAIN_DATA, 4, DATA),
            // A transfer can be in a data chain. The channel ignores the next code.
            (0x08, 0, 0, PROGRAM + 24),
            (0, 0, 0, 0),
            (0, CHAIN_DATA | SKIP, 3, DATA + 0x100),
            (0, 0, 3, DATA + 0x200),
        ];
        assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 5));
        assert_eq!(bench.read(u64::from(DATA), 5), [1, 2, 3, 4, 0]);
        assert_eq!(bench.read(u64::from(DATA) + 0x100, 3), [0; 3]);
        assert_eq!(bench.read(u64::from(DATA) + 0x200, 3), [8, 9, 10]);
        assert_eq!(bench.medium.lock().unwrap().commands.len(), 1);
    }
}

#[test]
fn a_data_chain_supplies_one_record() {
    let bench = bench(0);
    bench.store(DATA, 0x0102_0304_0506_0708);
    let commands =
        [(code::WRITE, CHAIN_DATA, 2, DATA), (0, CHAIN_DATA | SKIP, 1, DATA + 4), (0, 0, 2, DATA)];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 3));
    assert_eq!(bench.medium.lock().unwrap().written, [[1, 2, 5, 1, 2]]);
}

#[test]
fn a_record_that_ends_before_the_data_chain_has_an_incorrect_length() {
    let bench = bench(4);
    // The length flag has no effect in a command that chains data.
    let commands = [(code::READ, CHAIN_DATA | QUIET, 4, DATA), (0, 0, 2, DATA + 8)];
    let length = ChannelStatus::INCORRECT_LENGTH.0;
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, length, 2, 2));
    let commands = [(code::READ, CHAIN_DATA | QUIET, 5, DATA), (0, 0, 2, DATA + 8)];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, length, 1, 1));
}

#[test]
fn a_read_backward_stores_from_the_last_byte() {
    let bench = bench(6);
    let commands = [(code::READ_BACKWARD, CHAIN_DATA, 4, DATA + 1), (0, 0, 2, DATA + 0x105)];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 2));
    assert_eq!(bench.read(u64::from(DATA) - 2, 5), [3, 4, 5, 6, 0]);
    assert_eq!(bench.read(u64::from(DATA) + 0x104, 2), [1, 2]);
}

#[test]
fn a_command_chain_continues_until_a_command_has_no_flag() {
    let bench = bench(1);
    let commands = [
        (code::CONTROL, CHAIN_COMMAND, 1, 0),
        (code::SEARCH, CHAIN_COMMAND | QUIET, 1, DATA),
        // The status modifier skips this command.
        (code::READ, CHAIN_COMMAND, 1, 0xFF_FFFF),
        (code::READ, 0, 1, DATA),
    ];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 4));
    let medium = bench.medium.lock().unwrap();
    let seen: Vec<_> = medium
        .commands
        .iter()
        .map(|command| (command.code, command.previous, command.chains))
        .collect();
    assert_eq!(
        seen,
        [
            (code::CONTROL, None, true),
            (code::SEARCH, Some(code::CONTROL), true),
            (code::READ, Some(code::SEARCH), false),
        ]
    );
}

#[test]
fn a_transfer_must_be_correct() {
    let program = ChannelStatus::PROGRAM_CHECK.0;
    for (commands, used) in [
        // A transfer to a transfer.
        (vec![(0x08, 0, 0, PROGRAM + 8), (0x08, 0, 0, PROGRAM + 16), (code::READ, 0, 1, DATA)], 2),
        // A transfer to an address that is not in storage, or that is not a doubleword.
        (vec![(0x08, 0, 0, 0x7FFF_FFF8)], 1),
        (vec![(0x08, 0, 0, PROGRAM + 12)], 1),
        // Format 1 has no flags and no count.
        (vec![(0x08, 0x40, 0, PROGRAM + 8), (code::READ, 0, 1, DATA)], 1),
        // A loop without data.
        (vec![(code::CONTROL, CHAIN_COMMAND, 1, 0), (0x08, 0, 0, PROGRAM)], 2),
    ] {
        let response = bench(1).run(NONE, &commands);
        assert_eq!(summary(&response).1, program, "{commands:?}");
        assert_eq!(summary(&response).3, used, "{commands:?}");
        assert_eq!(response.status.flags.0 & 0xFF, 0x17);
    }
}

#[test]
fn an_invalid_command_is_a_program_check() {
    for command in [
        (0x00, 0, 1, DATA),
        (0x18, 0, 1, DATA),
        (code::READ, 0, 1, DATA | 0x8000_0000),
        (code::READ, 0, 1, 0x10_0000),
        (code::READ, 0, 2, 0xFFFF),
        (code::READ, CHAIN_DATA, 0, DATA),
        // The request does not permit a suspension or modified addresses.
        (code::READ, 0x02, 1, DATA),
        (code::READ, MODIFIED, 1, DATA),
        (code::READ, INDIRECT, 1, DATA + 2),
    ] {
        let bench = bench(1);
        let status = summary(&bench.run(NONE, &[command]));
        assert_eq!((status.0, status.1, status.3), (0, 0x20, 1), "{command:?}");
        assert!(bench.medium.lock().unwrap().commands.is_empty());
    }
}

#[test]
fn format_0_has_24_bit_addresses() {
    let bench = bench(2);
    bench.store(PROGRAM, 0x0800_0000_0000_0000 | u64::from(PROGRAM + 16) << 32);
    bench.store(PROGRAM + 16, 0x0200_0000_0000_0002 | u64::from(DATA) << 32);
    let flags = RequestFlags::PATHS;
    let request = hh_channel::Request { program: PROGRAM, flags, ..Default::default() };
    bench.subchannel.start(&request);
    assert_eq!(summary(&bench.status()), (GOOD, 0, 0, 3));
    assert_eq!(bench.read(u64::from(DATA), 2), [1, 2]);
    // An area cannot continue after the last 24-bit address.
    bench.store(PROGRAM + 16, 0x02FF_FFFF_0000_0002);
    bench.subchannel.start(&request);
    assert_eq!(summary(&bench.status()).1, 0x20);
}

#[test]
fn storage_protection_ends_the_transfer() {
    let bench = bench(20);
    let keys = bench.storage.keys();
    keys.set(u64::from(DATA), KeyBlock::FourK, StorageKey::new(0x30));
    keys.set(u64::from(DATA) + 0x1000, KeyBlock::FourK, StorageKey::new(0x40));
    let key_3 = RequestFlags(0x3000_0000);
    let commands = [(code::READ, 0, 20, DATA + 0xFF0)];
    assert_eq!(summary(&bench.run(key_3, &commands)), (GOOD, 0x10, 4, 1));
    assert_eq!(bench.read(u64::from(DATA) + 0xFF0, 18)[14..], [15, 16, 0, 0]);
    // A fetch needs fetch protection for an error.
    let commands = [(code::WRITE, 0, 20, DATA + 0xFF0)];
    assert_eq!(summary(&bench.run(key_3, &commands)), (GOOD, 0, 0, 1));
    keys.set(u64::from(DATA) + 0x1000, KeyBlock::FourK, StorageKey::new(0x48));
    assert_eq!(summary(&bench.run(key_3, &commands)), (GOOD, 0x10, 4, 1));
    // The command words have the same protection.
    keys.set(u64::from(PROGRAM), KeyBlock::FourK, StorageKey::new(0x48));
    assert_eq!(summary(&bench.run(key_3, &commands)), (0, 0x10, 0, 1));
}

#[test]
fn indirect_addresses_divide_the_data() {
    let bench = bench(20);
    // The short form has one word for each 2K block.
    bench.store(0x2000, 0x0000_37F8_0000_5800);
    let commands = [(code::READ, INDIRECT, 20, 0x2000)];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 1));
    assert_eq!(bench.read(0x37F8, 9), [1, 2, 3, 4, 5, 6, 7, 8, 0]);
    assert_eq!(bench.read(0x5800, 12), (9..=20).collect::<Vec<u8>>());
    // Only the first address can be in the middle of a block.
    bench.store(0x2000, 0x0000_37F8_0000_5808);
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0x20, 12, 1));
    // The long form has one word for each 4K block or 2K block.
    for (flags, first) in [
        (RequestFlags::LONG_ADDRESSES, 0x3FF8),
        (RequestFlags::LONG_ADDRESSES | RequestFlags::LONG_ADDRESSES_2K, 0x47F8),
    ] {
        bench.store(0x2000, first);
        bench.store(0x2008, 0x6000);
        assert_eq!(summary(&bench.run(flags, &commands)), (GOOD, 0, 0, 1));
        assert_eq!(bench.read(first, 8), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(bench.read(0x6000, 12), (9..=20).collect::<Vec<u8>>());
    }
}

#[test]
fn a_read_backward_can_use_indirect_addresses() {
    let bench = bench(12);
    bench.store(0x2000, 0x0000_3803_0000_5FFF);
    let commands = [(code::READ_BACKWARD, INDIRECT, 12, 0x2000)];
    assert_eq!(summary(&bench.run(NONE, &commands)), (GOOD, 0, 0, 1));
    assert_eq!(bench.read(0x3800, 5), [9, 10, 11, 12, 0]);
    assert_eq!(bench.read(0x5FF8, 8), [1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn modified_indirect_addresses_have_their_own_lengths() {
    let bench = bench(10);
    let flags = RequestFlags::MODIFIED_ADDRESSES;
    let commands = [(code::READ, MODIFIED, 10, 0x2000)];
    let list = |words: [(u64, u64); 3]| {
        for (index, (control, address)) in words.into_iter().enumerate() {
            bench.store(0x2000 + 16 * index as u32, control);
            bench.store(0x2008 + 16 * index as u32, address);
        }
    };
    list([(3, 0x3FFD), (0x40_0002, 0x5000), (0x80_0005, 0x6001)]);
    assert_eq!(summary(&bench.run(flags, &commands)), (GOOD, 0, 0, 1));
    assert_eq!(bench.read(0x3FFD, 4), [1, 2, 3, 0]);
    assert_eq!(bench.read(0x5000, 2), [0, 0]);
    assert_eq!(bench.read(0x6001, 5), [6, 7, 8, 9, 10]);
    for (words, residual) in [
        // An area that continues in the next page.
        ([(4, 0x3FFD), (0, 0), (0, 0)], 10),
        // The last word before the end of the count.
        ([(3, 0x3000), (0x80_0002, 0x5000), (5, 0x6000)], 5),
        // A length that is too large, and a length of zero.
        ([(3, 0x3000), (8, 0x5000), (0, 0)], 7),
        ([(3, 0x3000), (0, 0x5000), (0, 0)], 7),
    ] {
        list(words);
        assert_eq!(summary(&bench.run(flags, &commands)), (GOOD, 0x20, residual, 1));
    }
}

#[test]
fn a_command_can_ask_for_an_interruption_while_the_program_continues() {
    let bench = bench(1);
    let commands = [(code::CONTROL, CHAIN_COMMAND | INTERRUPT, 1, 0), (code::WAIT, 0, 1, DATA)];
    let response = bench.run(NONE, &commands);
    assert_eq!(response.status.flags.0, 0x0080_40C9);
    assert_eq!(summary(&response), (0, 0x80, 0, 1));
    bench.subchannel.clear();
    bench.status();
}

#[test]
fn an_initial_status_interruption_is_before_the_end() {
    let bench = bench(1);
    let response = bench.run(RequestFlags::INITIAL_STATUS, &[(code::WAIT, 0, 1, DATA)]);
    assert_eq!(response.status.flags.0, 0x00A4_40C9);
    bench.subchannel.clear();
    bench.status();
}

#[test]
fn a_device_can_ask_for_the_same_command_again() {
    let bench = bench(3);
    assert_eq!(summary(&bench.run(NONE, &[(code::RETRY, 0, 3, DATA)])), (GOOD, 0, 0, 1));
    assert_eq!(bench.medium.lock().unwrap().commands.len(), 3);
}

#[test]
fn the_sense_data_tell_why_a_command_failed() {
    let bench = bench(1);
    let failed = UnitStatus::FAILED.0;
    // The device has no command 0x5B.
    let bad = [(0x5B, 0, 8, DATA)];
    assert_eq!(summary(&bench.run(NONE, &bad)), (failed, 0, 0, 1));
    let sense = [(0x04, 0, 4, DATA)];
    assert_eq!(summary(&bench.run(NONE, &sense)), (GOOD, 0, 0, 1));
    assert_eq!(bench.read(u64::from(DATA), 4), [0x80, 0, 0, 0]);
    // The channel can put the same data in the response.
    bench.modify(PathFlags::ENABLED, PathControl::CONCURRENT_SENSE);
    let response = bench.run(NONE, &bad).to_bytes();
    assert_eq!(response[16..20], [1, 4, 0, 0]);
    assert_eq!(response[32..36], [0x80, 0, 0, 0]);
    bench.run(NONE, &sense);
    assert_eq!(bench.read(u64::from(DATA), 4), [0; 4]);
    // `SENSE ID` gives the type of the device.
    bench.run(NONE, &[(0xE4, 0, 4, DATA)]);
    assert_eq!(bench.read(u64::from(DATA), 4), [0xFF, 0x12, 0x34, 1]);
}

#[test]
fn the_address_limit_applies_to_the_selected_mode() {
    let bench = bench(1);
    bench.channels.set_address_limit(0x3000);
    let limit = RequestFlags::ADDRESS_LIMIT;
    for (mode, program_is_good) in [(PathFlags::LIMIT_HIGH, true), (PathFlags::LIMIT_LOW, false)] {
        bench.modify(PathFlags::ENABLED | mode, 0);
        // The program is below the limit, and the data are above it.
        let response = bench.run(limit, &[(code::READ, 0, 1, DATA)]);
        assert_eq!(summary(&response), (0, 0x20, u16::from(program_is_good), 1));
        assert_eq!(summary(&bench.run(NONE, &[(code::READ, 0, 1, DATA)])), (GOOD, 0, 0, 1));
    }
}
