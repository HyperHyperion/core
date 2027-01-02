// SPDX-License-Identifier: QPL-1.0
// SERVICE.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2023
// SERVICE.H    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
// Interpretive Execution - (C) Copyright Jan Jaeger, 1999-2012
// z/Architecture support - (C) Copyright Jan Jaeger, 1999-2012
// Translated to Rust from service.c and service.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The service processor.
//!
//! The operating system uses the service processor to get a description of the machine, and to
//! exchange text with the operator. For each function, it makes a control block in main storage
//! and executes the instruction `SERVC`. The service processor changes the control block, and
//! makes an external interruption pending.
//!
//! This crate knows nothing about CPUs. [`MachineFacts`] contains what the operating system can
//! ask about them.

mod block;
mod event;
mod information;
mod message;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{error, fmt};

use hh_storage::MainStorage;
use hh_text::CodePage;

use block::{Block, HEADER, Response};
use event::EventKind;
pub use information::{CHARACTERISTICS, MachineFacts, characteristic, cpu_function};
use message::Decoder;

/// The size of a page. Most control blocks must be in one page.
const PAGE: u64 = 0x1000;
/// The bits of a command that select the function. The other bits are the number of a resource.
const FUNCTION: u32 = 0xFFFF_00FF;
/// The bits of a command that contain its class.
const CLASS: u32 = 0xFF;
/// The class of the commands that never complete immediately.
const DEFERRED: u32 = 0x01;
/// The interruption parameter tells that there are events for the operating system.
const EVENT_PENDING: u32 = 1;
/// The part of the interruption parameter that contains the address of a control block.
const ADDRESS: u32 = 0xFFFF_FFF8;
/// The largest number of characters in a command for the operating system. The control block
/// contains the length, with four other bytes, in one byte.
const LONGEST_COMMAND: usize = 251;

/// Receives the news that the operating system has for the operator. The CPU waits until the
/// function returns.
pub trait Operator: Send + Sync {
    /// Receives a message of the operating system.
    ///
    /// - `text`: the message.
    fn message(&self, text: &str);

    /// Receives the name of the operating system.
    ///
    /// - `system`: the names.
    fn identified(&self, system: &SystemIdentity);

    /// Receives the news that the operating system started or stopped to use the console.
    ///
    /// - `is_active`: true if it uses the console now.
    fn changed(&self, is_active: bool);
}

/// The names that the operating system gives to the operator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemIdentity {
    /// The type of the system, such as `LINUX`.
    pub kind: String,
    /// The name of the system.
    pub name: String,
    /// The name of the group of systems.
    pub group: String,
    /// The version.
    pub level: u64,
}

/// The result of a service call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// An interruption tells the end of the function.
    Accepted,
    /// The function is complete, and there is no interruption.
    Complete,
    /// The operating system did not accept the interruption of the last function.
    Busy,
}

/// The reason why the operating system cannot receive data from the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// It does not accept this type of data now.
    NotReady(&'static str),
    /// The command has no text.
    Empty,
    /// The command has too many characters.
    TooLong,
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReady(data) => write!(f, "the operating system does not accept {data}"),
            Self::Empty => f.write_str("the command for the operating system is empty"),
            Self::TooLong => write!(f, "the command has more than {LONGEST_COMMAND} characters"),
        }
    }
}

impl error::Error for SendError {}

/// Data for the operating system.
enum Event {
    /// A command of the operator. An urgent command has a different event type.
    Command { text: Vec<u8>, is_urgent: bool },
    /// The operator requests that the system shuts down in this number of seconds.
    Shutdown(u16),
}

impl Event {
    /// Returns the type.
    fn kind(&self) -> EventKind {
        match self {
            Self::Command { is_urgent: false, .. } => EventKind::COMMAND,
            Self::Command { is_urgent: true, .. } => EventKind::URGENT,
            Self::Shutdown(_) => EventKind::SHUTDOWN,
        }
    }
}

/// The data that changes while the operating system runs.
#[derive(Default)]
struct State {
    /// The types of events that the operating system accepts: one bit for each type.
    accepted: u32,
    /// The types of events that the operating system sends.
    sent: u32,
    events: VecDeque<Event>,
    decoder: Decoder,
    page: &'static CodePage,
    /// The parameter that the operator gives for an initial program load.
    load_parameter: String,
    operator: Option<Arc<dyn Operator>>,
}

impl State {
    /// Returns true if the operating system uses the console.
    fn is_active(&self) -> bool {
        self.accepted & EventKind::CONSOLE_INPUT != 0 || self.sent & EventKind::CONSOLE_OUTPUT != 0
    }

    /// Returns the number of the next event that the operating system accepts. Urgent commands
    /// are first.
    fn next_event(&self) -> Option<usize> {
        let accepted = self.events.iter().enumerate();
        let accepted = accepted.filter(|(_, event)| self.accepted & event.kind().mask() != 0);
        accepted.min_by_key(|(_, event)| event.kind() != EventKind::URGENT).map(|(index, _)| index)
    }

    /// Returns the code page for text from and to the operating system.
    fn page(&self) -> &'static CodePage {
        self.decoder.page(self.page)
    }
}

/// The service processor of a machine.
pub struct ServiceProcessor {
    state: Mutex<State>,
    /// The parameter of the pending interruption. Zero means that there is none.
    parameter: AtomicU32,
    /// Tells the CPUs that there is a new interruption.
    wake: Box<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for ServiceProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceProcessor")
            .field("parameter", &self.parameter)
            .finish_non_exhaustive()
    }
}

impl ServiceProcessor {
    /// Makes a service processor.
    ///
    /// - `wake`: tells the CPUs that there is a new interruption.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { state: Mutex::default(), parameter: AtomicU32::new(0), wake: Box::new(wake) }
    }

    /// Locks the state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Selects the receiver of the news for the operator.
    ///
    /// - `operator`: the receiver.
    pub fn set_operator(&self, operator: Arc<dyn Operator>) {
        self.lock().operator = Some(operator);
    }

    /// Selects the usual code page for text. If the messages show that the operating system
    /// uses a different one, that page applies.
    ///
    /// - `page`: the code page.
    pub fn set_page(&self, page: &'static CodePage) {
        self.lock().page = page;
    }

    /// Changes the parameter that the operator gives for an initial program load.
    ///
    /// - `parameter`: a maximum of 8 characters.
    pub fn set_load_parameter(&self, parameter: &str) {
        self.lock().load_parameter = parameter.to_ascii_uppercase();
    }

    /// Returns the parameter for an initial program load, in the character set of the guest.
    pub fn load_parameter(&self) -> [u8; 8] {
        let state = self.lock();
        event::field(state.page, &state.load_parameter)
    }

    /// Removes all events, and the connection to the operating system.
    pub fn reset(&self) {
        let mut state = self.lock();
        (state.accepted, state.sent) = (0, 0);
        state.events.clear();
        state.decoder = Decoder::default();
        self.parameter.store(0, Ordering::Release);
    }

    /// Returns true if an interruption is pending.
    #[inline]
    pub fn has_interruption(&self) -> bool {
        self.parameter.load(Ordering::Acquire) != 0
    }

    /// Removes the pending interruption. The result is its parameter: the absolute address of
    /// a control block, and bits that are less significant than an address. It is `None` if a
    /// different CPU accepted the interruption.
    pub fn take_interruption(&self) -> Option<u32> {
        let _state = self.lock();
        Some(self.parameter.swap(0, Ordering::AcqRel)).filter(|&parameter| parameter != 0)
    }

    /// Does a function for the operating system.
    ///
    /// - `storage`: main storage.
    /// - `address`: the absolute address of the control block. All of the block is in main
    ///   storage.
    /// - `command`: the number of the function.
    /// - `facts`: describes the machine.
    pub fn call(
        &self,
        storage: &MainStorage,
        address: u32,
        command: u32,
        facts: &dyn Fn() -> MachineFacts,
    ) -> Result<Outcome, hh_storage::Addressing> {
        let mut state = self.lock();
        let mut block = Block::read(storage, address.into())?;
        let is_immediate = block.is_immediate() && command & CLASS != DEFERRED;
        if !is_immediate && self.parameter.load(Ordering::Acquire) & ADDRESS != 0 {
            return Ok(Outcome::Busy);
        }
        let response = match function(command) {
            None => Response::INVALID_COMMAND,
            Some(_) if block.crosses_page(address.into()) => Response::CROSSES_PAGE,
            Some(function) => function(&mut state, &mut block, facts),
        };
        block.respond(response);
        block.write(storage, address.into())?;
        // The operating system reads one event for each interruption.
        let has_event = command & FUNCTION == READ_EVENT && state.next_event().is_some();
        if has_event {
            self.parameter.fetch_or(EVENT_PENDING, Ordering::AcqRel);
        }
        if !is_immediate {
            self.parameter.fetch_or(address, Ordering::AcqRel);
        }
        if has_event || !is_immediate {
            (self.wake)();
        }
        Ok(if is_immediate { Outcome::Complete } else { Outcome::Accepted })
    }

    /// Gives an event to the operating system.
    ///
    /// - `event`: the event.
    /// - `data`: describes the event, for an error message.
    fn send(
        &self,
        event: impl FnOnce(&State) -> Event,
        data: &'static str,
    ) -> Result<(), SendError> {
        let mut state = self.lock();
        let event = event(&state);
        if state.accepted & event.kind().mask() == 0 {
            return Err(SendError::NotReady(data));
        }
        state.events.push_back(event);
        self.parameter.fetch_or(EVENT_PENDING, Ordering::AcqRel);
        drop(state);
        (self.wake)();
        Ok(())
    }

    /// Gives a command of the operator to the operating system.
    ///
    /// - `text`: the command.
    /// - `is_urgent`: the system must do this command before all others.
    pub fn send_command(&self, text: &str, is_urgent: bool) -> Result<(), SendError> {
        if text.is_empty() {
            return Err(SendError::Empty);
        }
        if text.chars().count() > LONGEST_COMMAND {
            return Err(SendError::TooLong);
        }
        let event =
            |state: &State| Event::Command { text: event::encode(state.page(), text), is_urgent };
        self.send(event, if is_urgent { "urgent commands" } else { "commands" })
    }

    /// Requests that the operating system shuts down.
    ///
    /// - `seconds`: the time that the system has for this.
    pub fn request_shutdown(&self, seconds: u16) -> Result<(), SendError> {
        self.send(|_| Event::Shutdown(seconds), "a request to shut down")
    }

    /// Returns true if the operating system accepts a request to shut down.
    pub fn can_shut_down(&self) -> bool {
        self.lock().accepted & EventKind::SHUTDOWN.mask() != 0
    }
}

/// Does a function with the control block.
type Function = fn(&mut State, &mut Block, &dyn Fn() -> MachineFacts) -> Response;

/// The command that reads an event.
const READ_EVENT: u32 = 0x0077_0005;

/// Finds the function for a command.
///
/// - `command`: the command.
fn function(command: u32) -> Option<Function> {
    Some(match command & FUNCTION {
        0x0002_0001 => |state, block, facts| {
            let parameter = event::field(state.page, &state.load_parameter);
            information::describe_machine(block, &facts(), parameter)
        },
        0x0003_0001 => |_, block, facts| information::describe_paths(block, &facts().paths),
        0x001C_0001 => |_, block, _| information::describe_channels(block),
        0x0025_0001 => |_, block, facts| {
            information::describe_expanded_storage(block, facts().expanded_storage)
        },
        0x0076_0005 => |state, block, _| write_event(state, block),
        READ_EVENT => |state, block, _| read_event(state, block),
        0x0078_0005 => |state, block, _| exchange_masks(state, block),
        _ => return None,
    })
}

/// Receives events from the operating system.
///
/// - `state`: the state.
/// - `block`: the control block.
fn write_event(state: &mut State, block: &mut Block) -> Response {
    let (page, operator) = (state.page, state.operator.clone());
    match EventKind(block.byte(HEADER + event::KIND)) {
        EventKind::MESSAGE | EventKind::URGENT => message::receive(block, |text| {
            if let (Some(text), Some(operator)) = (state.decoder.decode(text, page), &operator) {
                operator.message(&text);
            }
        }),
        EventKind::IDENTITY => match event::identity(block, state.page()) {
            Some(identity) => {
                if let Some(operator) = operator {
                    operator.identified(&identity);
                }
                Response::COMPLETE
            }
            None => Response::LENGTH_ERROR,
        },
        _ => Response::SYNTAX_ERROR,
    }
}

/// Gives the next event to the operating system.
///
/// - `state`: the state.
/// - `block`: the control block.
fn read_event(state: &mut State, block: &mut Block) -> Response {
    let Some(index) = state.next_event() else {
        return if state.events.is_empty() { Response::NO_EVENTS } else { Response::SUPPRESSED };
    };
    let data = match &state.events[index] {
        Event::Command { text, .. } => event::command(text),
        Event::Shutdown(seconds) => event::shutdown(*seconds),
    };
    let kind = state.events[index].kind();
    let response = block.put_event(kind, &data);
    if response == Response::COMPLETE {
        state.events.remove(index);
    }
    response
}

/// Exchanges the types of events that each side accepts and sends.
///
/// - `state`: the state.
/// - `block`: the control block: the length of each mask, and four masks. The operating system
///   supplies the first two.
fn exchange_masks(state: &mut State, block: &mut Block) -> Response {
    /// The places of the length and of the masks.
    const LENGTH: usize = HEADER + 2;
    const MASKS: usize = HEADER + 4;
    let length = usize::from(block.halfword(LENGTH));
    if MASKS + 4 * length > block.len() {
        return Response::MASK_LENGTH_ERROR;
    }
    // A mask that is shorter than 32 bits has zeros at the end.
    let mask = |index: usize| {
        (0..4).fold(0, |mask, byte| {
            let value = if byte < length { block.byte(MASKS + index * length + byte) } else { 0 };
            mask << 8 | u32::from(value)
        })
    };
    let was_active = state.is_active();
    (state.accepted, state.sent) = (mask(0), mask(1));
    for (index, mask) in [(2, EventKind::ACCEPTED), (3, EventKind::SENT)] {
        let mut bytes = vec![0; length];
        for (byte, value) in bytes.iter_mut().zip(mask.to_be_bytes()) {
            *byte = value;
        }
        block.put(MASKS + index * length, &bytes);
    }
    if state.is_active() != was_active
        && let Some(operator) = &state.operator
    {
        operator.changed(state.is_active());
    }
    Response::COMPLETE
}

#[cfg(test)]
mod tests;
