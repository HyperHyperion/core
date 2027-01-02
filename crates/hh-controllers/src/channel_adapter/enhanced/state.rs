// SPDX-License-Identifier: QPL-1.0
// CTCADPT.C    (C) Copyright James A. Pierson, 2002-2012
//              (C) Copyright Roger Bowler, 2000-2012
//              (C) Copyright Peter J. Jansen, 2014-2020
//              (C) and others 2013-2021
// Translated to Rust from ctcadpt.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The state of the two sides of an adapter, and the effect of each command.
//!
//! Each side has a copy of the state of the two sides. A command of this side and a command of
//! the other side change it in the same way, with the two sides exchanged.

use hh_channel::{Sense, UnitStatus};
use hh_devices::network::Message;

use crate::channel_adapter::function::Function;

/// The sense data if the program of the other side cannot operate.
pub(super) const NOT_READY: u8 = Sense::INTERVENTION_REQUIRED | Sense::OPERATION_CHECK;
/// The status if the two sides sent a command at the same time, and the other one has the
/// priority.
const COLLISION: UnitStatus = UnitStatus(UnitStatus::BUSY.0 | UnitStatus::ATTENTION.0);

/// The state of one side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Side {
    // In these states, a command waits for a command of the other side.
    Prepare,
    Control,
    Read,
    Write,
    /// No command waits.
    Available,
    /// The program of this side did not use the adapter after a reset.
    NotReady,
}

impl Side {
    /// Returns the state that a message contains.
    ///
    /// - `state`: the byte of the message. The other bits are for the sender only.
    fn from_byte(state: u8) -> Self {
        match state & 7 {
            0 => Self::Prepare,
            1 => Self::Control,
            2 => Self::Read,
            3 => Self::Write,
            5 => Self::NotReady,
            _ => Self::Available,
        }
    }

    /// Returns true if a command waits.
    fn is_working(self) -> bool {
        !matches!(self, Self::Available | Self::NotReady)
    }
}

/// The effect of a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Effect {
    /// The new state of the side with the command. It is `None` if the state stays the same.
    side: Option<Side>,
    /// The status for the program.
    pub(super) status: UnitStatus,
    /// The adapter must tell the other side.
    pub(super) sends: bool,
    /// The command ends the command that waits on the other side.
    pub(super) completes: bool,
    /// The command waits for a command of the other side.
    pub(super) waits: bool,
    /// The program of the other side gets the status "attention".
    asks: bool,
}

impl Effect {
    /// The command does not need the other side.
    const LOCAL: Self = Self::status(UnitStatus::COMPLETE);

    /// The command only gives a status to its program.
    ///
    /// - `status`: the status.
    const fn status(status: UnitStatus) -> Self {
        Self { side: None, status, sends: false, completes: false, waits: false, asks: false }
    }

    /// The command goes to the other side, and does not wait.
    ///
    /// - `side`: the new state.
    /// - `status`: the status.
    const fn send(side: Option<Side>, status: UnitStatus) -> Self {
        Self { side, sends: true, ..Self::status(status) }
    }

    /// The command waits for the other side.
    ///
    /// - `side`: the new state.
    const fn wait(side: Side) -> Self {
        Self { waits: true, ..Self::send(Some(side), UnitStatus(0)) }
    }

    /// The command ends the command that waits on the other side. Then no command waits.
    const COMPLETES: Self =
        Self { completes: true, ..Self::send(Some(Side::Available), UnitStatus::COMPLETE) };

    /// Returns the effect of a command.
    ///
    /// - `function`: the function of the command.
    /// - `this`: the state of the side with the command.
    /// - `other`: the state of the other side.
    fn of(function: Function, this: Side, other: Side) -> Self {
        use Function as F;
        use Side as S;
        match (function, other) {
            (F::Reset, _) => Self {
                completes: !this.is_working() && other.is_working(),
                ..Self::send(Some(S::NotReady), UnitStatus(0))
            },
            _ if this.is_working() => Self::status(UnitStatus::BUSY),
            (F::SenseState | F::SenseIdentifier | F::ReadConfiguration, _) => Self::LOCAL,
            (F::Unknown, _) => Self::status(UnitStatus::FAILED),
            (_, S::NotReady) => Self::send(Some(S::Available), UnitStatus::UNIT_CHECK),

            (F::Prepare, S::Available) => Self::wait(S::Prepare),
            (F::Prepare, S::Prepare) | (F::SenseCommand, S::Control) => Self::COMPLETES,
            (F::Prepare | F::SenseCommand, _) => Self::LOCAL,

            (F::Read | F::ReadBackward, S::Write) => Self::COMPLETES,
            (F::Write | F::WriteEndOfFile, S::Read) => Self::COMPLETES,
            (F::WriteEndOfFile, S::Prepare | S::Available) => {
                Self::send(None, UnitStatus::COMPLETE)
            }
            (F::Control | F::Read | F::ReadBackward | F::Write, S::Prepare | S::Available) => {
                let side = match function {
                    F::Control => S::Control,
                    F::Write => S::Write,
                    _ => S::Read,
                };
                // A command that waits for any command needs no attention.
                let completes = other == S::Prepare;
                Self { completes, asks: !completes, ..Self::wait(side) }
            }
            (F::NoOperation | F::ExtendedMode | F::BasicMode, S::Prepare) => {
                Self::send(None, UnitStatus::COMPLETE)
            }
            (F::NoOperation | F::ExtendedMode | F::BasicMode, S::Available) => {
                Self::send(Some(S::Available), UnitStatus::COMPLETE)
            }
            _ => Self::status(COLLISION),
        }
    }
}

/// The end of a command that waited.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Answer {
    /// The status for the program.
    pub(super) status: UnitStatus,
    /// The data for a command that reads.
    pub(super) data: Vec<u8>,
}

/// A status that the program must get because of a command of the other side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Request {
    /// The other side became ready.
    Ready,
    /// The other side waits. See [`State::needs_attention`].
    Attention,
}

/// The state of an adapter.
#[derive(Debug)]
pub(super) struct State {
    this: Side,
    other: Side,
    /// The last command of this side.
    code: u8,
    /// The last command of the other side.
    other_code: u8,
    is_extended: bool,
    other_is_extended: bool,
    /// The mode after a reset.
    starts_extended: bool,
    /// The other side wrote the end of a file, and the program did not read it yet.
    has_end_of_file: bool,
    /// This side has the priority if the two sides send a command at the same time.
    is_first: bool,
    /// The other side sent no command yet.
    is_new: bool,
    /// The first sense byte.
    pub(super) sense: u8,
    /// The data of a command of the other side that waits.
    data: Vec<u8>,
    /// The end of the command that waits.
    pub(super) answer: Option<Answer>,
    /// The other side waits, and the program does not know it.
    pub(super) needs_attention: bool,
}

impl State {
    /// Makes the state of a new adapter.
    ///
    /// - `is_extended`: the adapter starts in the extended mode.
    pub(super) fn new(is_extended: bool) -> Self {
        Self {
            this: Side::NotReady,
            other: Side::NotReady,
            code: 0,
            other_code: 0,
            is_extended,
            other_is_extended: is_extended,
            starts_extended: is_extended,
            has_end_of_file: false,
            is_first: false,
            is_new: true,
            sense: NOT_READY,
            data: Vec::new(),
            answer: None,
            needs_attention: false,
        }
    }

    /// Returns true if one of the sides selected the extended mode.
    fn is_extended(&self) -> bool {
        self.is_extended || self.other_is_extended
    }

    /// Returns the function of a command code.
    ///
    /// - `code`: the code.
    pub(super) fn function(&self, code: u8) -> Function {
        Function::of(code, self.is_extended())
    }

    /// Returns a state as the commands see it. The basic mode cannot know that a side is not
    /// ready.
    ///
    /// - `side`: the state.
    fn visible(&self, side: Side) -> Side {
        if side == Side::NotReady && !self.is_extended() { Side::Available } else { side }
    }

    /// Returns true if the program of the other side did not use the adapter.
    pub(super) fn other_is_absent(&self) -> bool {
        self.visible(self.other) == Side::NotReady
    }

    /// Returns true if a command of this side waits.
    pub(super) fn waits(&self) -> bool {
        self.this.is_working()
    }

    /// Returns the last command of the other side. It is zero if no command waits there.
    pub(super) fn other_command(&self) -> u8 {
        if self.visible(self.other) == Side::Available { 0 } else { self.other_code }
    }

    /// Starts a command of this side. Call [`State::sent`] after the adapter sent it.
    ///
    /// - `code`: the command code.
    /// - `function`: its function.
    pub(super) fn start(&mut self, code: u8, function: Function) -> Effect {
        self.code = code;
        self.answer = None;
        let effect = Effect::of(function, self.this, self.visible(self.other));
        if effect.status.contains(UnitStatus::ATTENTION) {
            self.needs_attention = false;
        }
        if effect.status.contains(UnitStatus::BUSY) {
            return effect;
        }
        if std::mem::take(&mut self.has_end_of_file) && function.is_read() {
            return Effect::status(UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION);
        }
        match function {
            Function::ExtendedMode => self.is_extended = true,
            Function::BasicMode => self.is_extended = false,
            _ => {}
        }
        self.this = effect.side.unwrap_or(self.this);
        effect
    }

    /// Returns a command of this side as a message.
    ///
    /// - `count`: the count of the command.
    /// - `data`: the data, if the command writes.
    pub(super) fn message<'a>(&self, count: u16, data: &'a [u8]) -> Message<'a> {
        Message { code: self.code, state: self.this as u8, count, data }
    }

    /// Records that a command of this side went to the other side. The result is the data of
    /// the command that it completed there.
    ///
    /// - `effect`: the result of [`State::start`].
    pub(super) fn sent(&mut self, effect: &Effect) -> Vec<u8> {
        if !effect.completes {
            return Vec::new();
        }
        self.other = Side::Available;
        self.needs_attention = false;
        std::mem::take(&mut self.data)
    }

    /// Ends the command that waits, if there is one.
    ///
    /// - `side`: the new state of this side.
    /// - `status`: the status for the program.
    /// - `data`: the data for a command that reads.
    fn end(&mut self, side: Side, status: UnitStatus, data: Vec<u8>) {
        if self.this.is_working() {
            self.answer = Some(Answer { status, data });
        }
        self.this = side;
    }

    /// Returns this side to its initial state, and returns the command for the other side.
    pub(super) fn reset(&mut self) -> Message<'static> {
        if self.is_new {
            self.sense = NOT_READY;
        }
        self.end(Side::NotReady, UnitStatus::COMPLETE, Vec::new());
        if self.other.is_working() {
            self.other = Side::Available;
        }
        (self.code, self.other_code) = (0, 0);
        self.has_end_of_file = false;
        self.is_extended = self.starts_extended;
        self.forget_data();
        self.message(0, &[])
    }

    /// Forgets the command of the other side.
    fn forget_data(&mut self) {
        self.data.clear();
        self.needs_attention = false;
    }

    /// Records a new connection with the other side.
    ///
    /// - `is_first`: see [`State`].
    pub(super) fn connect(&mut self, is_first: bool) {
        self.is_first = is_first;
        self.other_code = 0;
        self.forget_data();
    }

    /// Records that the connection with the other side ended.
    pub(super) fn lose(&mut self) {
        self.end(Side::NotReady, UnitStatus::FAILED, Vec::new());
        self.other = Side::NotReady;
        self.other_code = 0;
        self.has_end_of_file = false;
        self.sense = NOT_READY;
        self.forget_data();
    }

    /// Does a command of the other side.
    ///
    /// - `message`: the command.
    pub(super) fn receive(&mut self, message: Message<'_>) -> Option<Request> {
        let function = self.function(message.code);
        if function == Function::Reset {
            self.sense |= NOT_READY;
            self.forget_data();
            self.other_is_extended = self.starts_extended;
        } else {
            self.sense &= !NOT_READY;
            self.is_new = false;
        }
        // The other side cannot send a command while a different command waits.
        let other = if self.other.is_working() { Side::Available } else { self.other };
        let effect = |state: &Self| Effect::of(function, other, state.visible(state.this));
        let mut is_collision = false;
        // If this is not correct for the state, this side sent a command at the same time. The
        // other side thus did not know it.
        let waits = matches!(
            function,
            Function::Control | Function::Read | Function::ReadBackward | Function::Write
        );
        if waits && effect(self).status == COLLISION {
            if self.is_first {
                return None;
            }
            is_collision = true;
            self.end(Side::Available, COLLISION, Vec::new());
        }
        let Effect { side, completes, mut asks, .. } = effect(self);
        match function {
            Function::ExtendedMode => self.other_is_extended = true,
            Function::BasicMode => self.other_is_extended = false,
            _ => {}
        }
        let was_absent = self.other_is_absent();
        self.other = Side::from_byte(message.state);
        self.other_code = message.code;
        let is_prepare_ended = function == Function::Prepare && self.this.is_working();
        let is_reset_ended = self.visible(self.this) == Side::NotReady && self.other.is_working();
        if is_prepare_ended || is_reset_ended {
            // A command or a reset of this side ends this command when it arrives there.
            self.other = Side::Available;
        }
        let has_ended_read = function == Function::WriteEndOfFile && self.this == Side::Read;
        if function == Function::Write {
            self.data = message.data.to_vec();
        } else if function == Function::WriteEndOfFile && !has_ended_read {
            self.has_end_of_file = true;
        } else if function.is_read() && asks && self.function(self.code) == Function::WriteEndOfFile
        {
            // The end of the file possibly ended this command before it arrived. The messages do
            // not tell if the program sent the command after that. Hyperion does the same.
            self.other = Side::Available;
            asks = false;
        }
        if completes {
            let status = match function {
                Function::Reset => UnitStatus::FAILED,
                _ if has_ended_read => UnitStatus::COMPLETE | UnitStatus::UNIT_EXCEPTION,
                _ => UnitStatus::COMPLETE,
            };
            let data = match self.this {
                Side::Read => std::mem::take(&mut self.data),
                _ => Vec::new(),
            };
            self.end(Side::Available, status, data);
            self.other = side.unwrap_or(self.other);
            None
        } else if was_absent && !self.other_is_absent() {
            Some(Request::Ready)
        } else if asks && !is_collision && self.other.is_working() {
            self.needs_attention = true;
            Some(Request::Attention)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// A message on its way: the code, the state and the data.
    type Packet = (u8, u8, Vec<u8>);

    /// One side, with the messages that go to it.
    struct Machine {
        state: State,
        queue: VecDeque<Packet>,
        waits: bool,
    }

    /// Starts a command on one side. The result is `None` if the command waits.
    ///
    /// - `machines`: the two sides.
    /// - `index`: the side with the command.
    /// - `code`: the command code.
    /// - `data`: the data.
    fn start(machines: &mut [Machine; 2], index: usize, code: u8, data: &[u8]) -> Option<Answer> {
        let machine = &mut machines[index];
        let function = machine.state.function(code);
        let effect = machine.state.start(code, function);
        if !effect.sends {
            return Some(Answer { status: effect.status, data: Vec::new() });
        }
        let message = machine.state.message(0, data);
        let packet = (message.code, message.state, data.to_vec());
        let data = machine.state.sent(&effect);
        machine.waits = effect.waits;
        machines[1 - index].queue.push_back(packet);
        (!effect.waits).then_some(Answer { status: effect.status, data })
    }

    /// Gives the next message to one side.
    ///
    /// - `machine`: the side.
    fn deliver(machine: &mut Machine) -> Option<Request> {
        let (code, state, data) = machine.queue.pop_front()?;
        machine.state.receive(Message { code, state, count: data.len() as u16, data: &data })
    }

    /// Makes two sides that are connected.
    ///
    /// - `is_extended`: the sides start in the extended mode.
    fn machines(is_extended: bool) -> [Machine; 2] {
        [true, false].map(|is_first| {
            let mut state = State::new(is_extended);
            state.connect(is_first);
            Machine { state, queue: VecDeque::new(), waits: false }
        })
    }

    #[test]
    fn the_side_with_the_priority_waits_after_a_collision() {
        let mut machines = machines(false);
        assert_eq!(start(&mut machines, 0, 0x01, b"one"), None);
        assert_eq!(start(&mut machines, 1, 0x01, b"two"), None);
        assert_eq!(deliver(&mut machines[0]), None);
        assert_eq!(machines[0].state.answer, None);
        // The status of the command tells the program that the other side waits.
        assert_eq!(deliver(&mut machines[1]), None);
        let answer = machines[1].state.answer.take().unwrap();
        assert_eq!(answer, Answer { status: COLLISION, data: Vec::new() });
        let answer = start(&mut machines, 1, 0x02, b"").unwrap();
        assert_eq!(answer, Answer { status: UnitStatus::COMPLETE, data: b"one".to_vec() });
        deliver(&mut machines[0]);
        assert_eq!(machines[0].state.answer.take().unwrap().status, UnitStatus::COMPLETE);
    }

    #[test]
    fn two_sides_never_wait_for_each_other() {
        // The end of a file is not in this test. See the comment in `receive`.
        let codes = [0x01, 0x02, 0x03, 0x07, 0x0C, 0x14, 0xE3];
        let mut random = 1_u32;
        let mut next = |limit: usize| {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (random >> 16) as usize % limit
        };
        for round in 0..2000 {
            let mut machines = machines(round % 2 == 0);
            // Now each side knows that the other one is ready.
            for index in [0, 1, 0] {
                start(&mut machines, index, 0x03, b"");
                deliver(&mut machines[1 - index]);
            }
            for _ in 0..60 {
                let index = next(2);
                if next(2) == 0 {
                    deliver(&mut machines[index]);
                    if machines[index].state.answer.take().is_some() {
                        machines[index].waits = false;
                    }
                } else if !machines[index].waits {
                    start(&mut machines, index, codes[next(codes.len())], b"data");
                }
                // After all messages arrived, the two sides have the same state.
                let [one, two] = &machines;
                if one.queue.is_empty() && two.queue.is_empty() {
                    assert!(!one.waits || !two.waits, "round {round}");
                    for (this, other) in [(one, two), (two, one)] {
                        assert_eq!(this.waits, this.state.this.is_working());
                        let state = this.state.visible(this.state.this);
                        assert_eq!(state, other.state.visible(other.state.other), "round {round}");
                    }
                }
            }
        }
    }
}
