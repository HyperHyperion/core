// SPDX-License-Identifier: QPL-1.0
// CPU.C        (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// IO.C         (C) Copyright Roger Bowler, 1994-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from cpu.c and io.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Input/output interruptions, and the access of a CPU to the channel subsystem.

use hh_channel::{ChannelMode, ChannelSubsystem, Interruption, Outcome, StatusWord};

use crate::arch::Arch;
use crate::cpu::Cpu;
use crate::transaction::Abort;

/// The place of the channel status word of S/370 in the prefix area.
const CHANNEL_STATUS: u64 = 0x40;
/// The place of the subsystem identification in the prefix area. In S/370, it is the place of
/// the device address.
const SUBSYSTEM_IDENTIFICATION: u64 = 0xB8;
/// The place of the interruption parameter in the prefix area.
const PARAMETER: u64 = 0xBC;
/// The place of the interruption identification in the prefix area of z/Architecture.
const IDENTIFICATION: u64 = 0xC0;

impl<A: Arch> Cpu<A> {
    /// Returns the channel subsystem.
    pub(crate) fn channels(&self) -> &ChannelSubsystem {
        &self.system.channels
    }

    /// Returns the channel set that an S/370 CPU uses.
    pub(crate) fn channel_set(&self) -> Option<u8> {
        self.channels().sets.of(self.cpu_address())
    }

    /// Does an input/output interruption if one is pending and permitted. It returns true if
    /// an interruption occurred.
    pub(crate) fn take_input_output(&mut self) -> bool {
        let pending = self.channels().pending_classes();
        if pending == 0 {
            return false;
        }
        let permitted = pending & A::input_output_mask(&self.psw, &self.control);
        if permitted == 0 {
            return false;
        }
        let has_interruption = if A::CHANNELS == ChannelMode::System370 {
            self.accept_from_channel(permitted)
        } else {
            self.channels()
                .accept_interruption(permitted, None)
                .map(|interruption| self.store_interruption(&interruption))
                .is_some()
        };
        if has_interruption {
            self.abort_between_instructions(Abort::INPUT_OUTPUT);
            if let Err(trap) = self.exchange_psw(A::INPUT_OUTPUT) {
                self.program_interruption(trap);
            }
        }
        has_interruption
    }

    /// Accepts an interruption of S/370, and stores the address and the status of the device.
    /// It returns false if there is no interruption.
    ///
    /// - `permitted`: one bit for each permitted channel.
    fn accept_from_channel(&mut self, permitted: u32) -> bool {
        let Some(set) = self.channel_set() else { return false };
        loop {
            let interruption = self.channels().accept_interruption(permitted, Some(set));
            let Some(Interruption { subchannel, .. }) = interruption else { return false };
            // A different CPU can get the status first, with `TEST I/O`.
            let (Outcome::Accepted, Some(response)) = subchannel.test() else { continue };
            let device = subchannel.device();
            self.store_channel_status(&response.status);
            if A::stores_interruption_code(&self.psw) {
                self.store_in_prefix(SUBSYSTEM_IDENTIFICATION + 1, set & 7);
                self.store_in_prefix(SUBSYSTEM_IDENTIFICATION + 2, device);
            } else {
                self.psw.interruption_code = device;
            }
            return true;
        }
    }

    /// Stores the channel status word of S/370.
    ///
    /// - `status`: the status of the device.
    pub(crate) fn store_channel_status(&self, status: &StatusWord) {
        self.store_bytes_in_prefix(CHANNEL_STATUS, &status.to_channel_status());
    }

    /// Stores the status bytes of the channel status word as zeros. The other bytes do not
    /// change.
    pub(crate) fn clear_channel_status(&self) {
        self.store_in_prefix(CHANNEL_STATUS + 4, 0u16);
    }

    /// Stores the data about an interruption of a subchannel in the prefix area.
    ///
    /// - `interruption`: the interruption.
    pub(crate) fn store_interruption(&self, interruption: &Interruption) {
        /// The program does not test the subchannel.
        const IS_FOR_QUEUES: u32 = 0x8000_0000;
        let Interruption { subchannel, parameter, class, is_for_queues } = interruption;
        self.store_in_prefix(SUBSYSTEM_IDENTIFICATION, subchannel.id().word());
        self.store_in_prefix(PARAMETER, *parameter);
        if A::CHANNELS == ChannelMode::ZArchitecture {
            let kind = if *is_for_queues { IS_FOR_QUEUES } else { 0 };
            self.store_in_prefix(IDENTIFICATION, kind | u32::from(*class) << 27);
        }
    }
}
