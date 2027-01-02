// SPDX-License-Identifier: QPL-1.0
// QETH.C       (C) Copyright Jan Jaeger,   1999-2012
//              (C) and others 2013-2021
// Translated to Rust from qeth.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The access of a device to its active queues.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::layout::{BUFFERS, Buffer, ELEMENTS, Element, Queue, Queues, state};
use super::{QueueControl, QueueError, QueueStorage};
use crate::transfer::Monitor;

/// The queues of a device while it uses them. When this value goes away, the queues are not
/// active.
pub struct ActiveQueues<'a> {
    control: &'a QueueControl,
    monitor: &'a dyn Monitor,
    storage: QueueStorage<'a>,
    queues: Arc<Queues>,
    /// The positions in the input queues and in the output queues.
    positions: [Positions; 2],
    /// The program must get an interruption.
    must_interrupt: bool,
}

/// The direction of a queue, as an index.
const INPUT: usize = 0;
/// See [`INPUT`].
const OUTPUT: usize = 1;

/// The position of the device in the queues of one direction.
struct Positions {
    /// The queue that the device uses next.
    queue: usize,
    /// The next buffer of each queue.
    buffers: Vec<usize>,
}

impl Positions {
    /// Returns the next buffer with a state, and keeps its position. The function goes through
    /// the queues and the buffers in a circle. Thus the device uses all buffers equally.
    ///
    /// - `queues`: the queues.
    /// - `storage`: main storage.
    /// - `wanted`: the state.
    fn find(
        &mut self,
        queues: &[Queue],
        storage: &QueueStorage<'_>,
        wanted: u8,
    ) -> Option<(usize, usize)> {
        for _ in 0..queues.len() {
            let states = queues[self.queue].states(storage);
            let (before, after) = states.split_at(self.buffers[self.queue]);
            let is_wanted = |state: &u8| *state == wanted;
            let found = after.iter().position(is_wanted).map(|index| before.len() + index);
            if let Some(index) = found.or_else(|| before.iter().position(is_wanted)) {
                self.buffers[self.queue] = index;
                return Some((self.queue, index));
            }
            self.queue = (self.queue + 1) % queues.len();
        }
        None
    }

    /// Goes to the buffer after the current one.
    fn advance(&mut self) {
        let position = &mut self.buffers[self.queue];
        *position = (*position + 1) % BUFFERS;
    }
}

impl<'a> ActiveQueues<'a> {
    /// Activates the queues. The result is `None` if the program did not supply queues.
    ///
    /// - `control`: the connection to the CPUs.
    /// - `monitor`: the subchannel.
    /// - `storage`: main storage.
    pub(crate) fn new(
        control: &'a QueueControl,
        monitor: &'a dyn Monitor,
        storage: QueueStorage<'a>,
    ) -> Option<Self> {
        let queues = control.state().queues.clone()?;
        let positions = [&queues.inputs, &queues.outputs]
            .map(|queues| Positions { queue: 0, buffers: vec![0; queues.len()] });
        control.is_active.store(true, Ordering::Release);
        monitor.set_queues_active(true);
        Some(Self { control, monitor, storage, queues, positions, must_interrupt: false })
    }

    /// Gives the program the interruption that it must get, and then waits until the program or
    /// a different thread calls the device. It returns false if the program ended the operation.
    ///
    /// - `limit`: the longest time to wait. Some programs do not signal the device.
    pub fn wait(&mut self, limit: Duration) -> bool {
        if std::mem::take(&mut self.must_interrupt) {
            let indicators = self.control.state().indicators;
            self.monitor.interrupt_for_queues(indicators.map(|indicators| indicators.class));
        }
        // The program ends the operation before it calls the device.
        if !self.monitor.is_stopped() {
            self.control.wait(limit);
        }
        !self.monitor.is_stopped()
    }

    /// Tells the program about a change. The interruption occurs at the next call of
    /// [`ActiveQueues::wait`].
    pub fn interrupt(&mut self) {
        /// The device completed a buffer.
        const COMPLETED: u8 = 0x01;
        self.indicate(COMPLETED);
    }

    /// Sets the indicators, and remembers that the program must get an interruption.
    ///
    /// - `bits`: the bits of the indicators.
    fn indicate(&mut self, bits: u8) {
        self.must_interrupt = true;
        let Some(indicators) = self.control.state().indicators else { return };
        for place in indicators.places() {
            // `QueueControl::set_indicators` examined the addresses. The program can change the
            // storage keys later, but this has no effect on the other device functions.
            let _ = self.storage.set_bits(place, bits);
        }
    }

    /// Returns the queues of one direction.
    ///
    /// - `direction`: the direction.
    fn queues(&self, direction: usize) -> &[Queue] {
        if direction == INPUT { &self.queues.inputs } else { &self.queues.outputs }
    }

    /// Returns the elements of the next buffer with a state. If a buffer has an error, the
    /// program gets it back.
    ///
    /// - `direction`: the direction of the queues.
    /// - `wanted`: the state.
    fn next(&mut self, direction: usize, wanted: u8) -> Option<Buffer> {
        loop {
            let queues = Arc::clone(&self.queues);
            let queues = if direction == INPUT { &queues.inputs } else { &queues.outputs };
            let found = self.positions[direction].find(queues, &self.storage, wanted);
            let (queue, index) = found?;
            match queues[queue].buffer(&self.storage, index) {
                Ok(buffer) => return Some(buffer),
                Err(_) => self.release(direction, state::ERROR),
            }
        }
    }

    /// Gives the current buffer to the program, and goes to the next one.
    ///
    /// - `direction`: the direction of the queue.
    /// - `new`: the new state of the buffer.
    fn release(&mut self, direction: usize, new: u8) {
        /// The device found an error.
        const ERROR: u8 = 0x80;
        let Positions { queue, buffers } = &self.positions[direction];
        let (queue, index) = (*queue, buffers[*queue]);
        self.queues(direction)[queue].set_state(self.storage.storage, index, new);
        self.positions[direction].advance();
        if new == state::ERROR {
            self.indicate(ERROR);
        }
    }

    /// Returns the next buffer that the program emptied, or `None` if there is none. The device
    /// must give it back with [`ActiveQueues::finish_input`].
    pub fn next_input(&mut self) -> Option<InputBuffer<'a>> {
        let buffer = self.next(INPUT, state::EMPTY)?;
        Some(InputBuffer { storage: self.storage.clone(), buffer, used: 0 })
    }

    /// Gives a buffer with data to the program. If the buffer has no data, the device continues
    /// to own it.
    ///
    /// - `buffer`: the buffer.
    pub fn finish_input(&mut self, mut buffer: InputBuffer<'_>) {
        if buffer.used == 0 {
            return;
        }
        buffer.buffer.elements[buffer.used - 1].flags[0] |= Element::LAST;
        let is_stored = buffer.buffer.store(&self.storage, buffer.used).is_ok();
        self.release(INPUT, if is_stored { state::FILLED } else { state::ERROR });
        if is_stored {
            self.interrupt();
        }
    }

    /// Gives the current input buffer back to the program, because the device cannot use it.
    pub fn reject_input(&mut self) {
        self.release(INPUT, state::ERROR);
    }

    /// Returns the next buffer with data of the program, or `None` if there is none. The device
    /// must give it back with [`ActiveQueues::finish_output`].
    pub fn next_output(&mut self) -> Option<OutputBuffer<'a>> {
        let buffer = self.next(OUTPUT, state::PRIMED)?;
        Some(OutputBuffer { storage: self.storage.clone(), buffer, element: 0, used: 0 })
    }

    /// Gives a buffer back to the program after the device got the data.
    ///
    /// - `buffer`: the buffer.
    /// - `is_correct`: false if the device found an error.
    pub fn finish_output(&mut self, buffer: &OutputBuffer<'_>, is_correct: bool) {
        self.release(OUTPUT, if is_correct { state::SENT } else { state::ERROR });
        let used = &buffer.buffer.elements[..=buffer.element.min(ELEMENTS - 1)];
        if is_correct && used.iter().any(|element| element.flags[3] & Element::INTERRUPT != 0) {
            self.interrupt();
        }
    }
}

impl Drop for ActiveQueues<'_> {
    fn drop(&mut self) {
        self.control.is_active.store(false, Ordering::Release);
        self.monitor.set_queues_active(false);
    }
}

/// A buffer that the program emptied.
pub struct InputBuffer<'a> {
    storage: QueueStorage<'a>,
    buffer: Buffer,
    /// The number of elements with data.
    used: usize,
}

impl InputBuffer<'_> {
    /// Returns true if the buffer contains data.
    pub fn has_data(&self) -> bool {
        self.used != 0
    }

    /// Adds a packet, which starts in an element of its own. It returns false if the buffer has
    /// no space for the packet.
    ///
    /// - `parts`: the parts of the packet, such as its header and its data.
    pub fn add(&mut self, parts: &[&[u8]]) -> Result<bool, QueueError> {
        let free = &mut self.buffer.elements[self.used..];
        let length = parts.iter().map(|part| part.len()).sum::<usize>();
        let space = free.iter().map(|element| element.length as usize).take_while(|&size| size > 0);
        if length == 0 || space.sum::<usize>() < length {
            return Ok(false);
        }
        let (mut current, mut offset) = (0, 0);
        for part in parts {
            let mut rest = *part;
            while !rest.is_empty() {
                if offset == free[current].length as usize {
                    (current, offset) = (current + 1, 0);
                }
                let element = &free[current];
                let (now, later) = rest.split_at(rest.len().min(element.length as usize - offset));
                self.storage.write(element.place.after(offset), now)?;
                offset += now.len();
                rest = later;
            }
        }
        free[current].length = offset as u32;
        for (index, element) in free[..=current].iter_mut().enumerate() {
            let part = match index {
                _ if index == current => Element::LAST_PART,
                0 => Element::FIRST_PART,
                _ => Element::MIDDLE_PART,
            };
            element.flags = [part, 0, 0, 0];
        }
        self.used += current + 1;
        Ok(true)
    }
}

/// A buffer with data of the program.
pub struct OutputBuffer<'a> {
    storage: QueueStorage<'a>,
    buffer: Buffer,
    /// The current element.
    element: usize,
    /// The number of bytes of the current element that the device got.
    used: usize,
}

impl OutputBuffer<'_> {
    /// Gets the next bytes of a packet. A packet can continue in the next element.
    ///
    /// - `into`: the buffer to fill.
    pub fn take(&mut self, mut into: &mut [u8]) -> Result<(), QueueError> {
        while !into.is_empty() {
            let element = &self.buffer.elements[self.element];
            let length = element.length as usize;
            if length == 0 {
                return Err(QueueError::Length);
            }
            if self.used == length {
                if !self.next_element() {
                    return Err(QueueError::Length);
                }
                continue;
            }
            let (now, later) = into.split_at_mut(into.len().min(length - self.used));
            self.storage.read(element.place.after(self.used), now)?;
            self.used += now.len();
            into = later;
        }
        Ok(())
    }

    /// Goes to the next element, which is the start of the next packet. It returns false if the
    /// buffer has no more data.
    pub fn next_element(&mut self) -> bool {
        let is_last = self.buffer.elements[self.element].flags[0] & Element::LAST != 0;
        if is_last || self.element + 1 == ELEMENTS {
            return false;
        }
        (self.element, self.used) = (self.element + 1, 0);
        true
    }
}
