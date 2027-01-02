// SPDX-License-Identifier: QPL-1.0
// COMM3705.C   (C) Copyright Roger Bowler, 2008-2012
//              (C) Copyright MHP, 2007 (see below)
// comm3705.c - (C) Copyright 2007 by MHP <ikj1234i at yahoo dot com>
// Translated to Rust from comm3705.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! A 3705 controller: the network, the port for the terminal, and the messages of the program.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::network::{Action, Network, Options};
use super::unit::{Format, Unit};
use crate::terminal::{Caller, Port, PortUser, TerminalKind, TerminalServer};
use crate::typewriter::Input;

/// The longest time in which a new client waits until the program completed the end of the last
/// connection.
const END_LIMIT: Duration = Duration::from_secs(3);

/// The function that the controller calls after it gets a message for the program.
type Listener = Box<dyn Fn() + Send + Sync>;
/// The function that gets the text of each message.
pub type Trace = Box<dyn Fn(String) + Send + Sync>;

/// The numbers of the commands of the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The commands that read.
    pub reads: u64,
    /// The commands that write.
    pub writes: u64,
}

/// The state that the program and the thread of the port use.
struct Shared {
    network: Mutex<Network>,
    /// A notification tells that the program wrote a message.
    written: Condvar,
    caller: Mutex<Option<Caller>>,
    on_data: Listener,
}

/// Locks a value.
///
/// - `mutex`: the value.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Changes the network because of an event of the terminal, and tells the program if there
    /// is a message.
    ///
    /// - `change`: makes the change.
    fn change(&self, change: impl FnOnce(&mut Network)) {
        let mut network = lock(&self.network);
        change(&mut network);
        let has_message = network.has_message();
        drop(network);
        if has_message {
            (self.on_data)();
        }
    }
}

impl PortUser for Shared {
    fn connect(&self, caller: Caller) {
        let is_display = caller.kind() != TerminalKind::Typewriter;
        // The program can need some messages to end the last connection. They must not end the
        // new one.
        let network = lock(&self.network);
        drop(self.written.wait_timeout_while(network, END_LIMIT, |network| network.is_ending()));
        *lock(&self.caller) = Some(caller);
        self.change(|network| network.connect(is_display));
    }

    fn receive(&self, input: Input) {
        self.change(|network| match input {
            Input::Data(data) => network.enter(data),
            Input::Break => network.interrupt(),
        });
    }

    fn disconnect(&self) {
        *lock(&self.caller) = None;
        self.change(Network::disconnect);
    }
}

/// A 3705 controller with its control program, and with one terminal.
pub struct FrontEnd {
    shared: Arc<Shared>,
    port: Port,
    format: Format,
    trace: Option<Trace>,
    reads: AtomicU64,
    writes: AtomicU64,
}

impl FrontEnd {
    /// Makes a controller, and opens its port.
    ///
    /// - `options`: the properties of the network.
    /// - `server`: the server that reads the protocol of the terminals.
    /// - `address`: the address of the port.
    /// - `note`: the line that the person at the terminal sees first.
    /// - `trace`: gets the text of each message. It is `None` if nobody needs the texts.
    /// - `on_data`: the controller calls this function after it gets a message for the program.
    pub fn open(
        options: Options,
        server: &TerminalServer,
        address: &str,
        note: String,
        trace: Option<Trace>,
        on_data: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            network: Mutex::new(Network::new(options)),
            written: Condvar::new(),
            caller: Mutex::new(None),
            on_data: Box::new(on_data),
        });
        let user = Arc::clone(&shared);
        let port = server.open_port(address, note, user)?;
        Ok(Self {
            shared,
            port,
            format: options.format,
            trace,
            reads: AtomicU64::new(0),
            writes: AtomicU64::new(0),
        })
    }

    /// Returns the TCP port.
    pub fn port(&self) -> Option<u16> {
        self.port.number()
    }

    /// Returns the client at the terminal.
    pub fn caller(&self) -> Option<Caller> {
        lock(&self.shared.caller).clone()
    }

    /// Returns the numbers of the commands.
    pub fn counts(&self) -> Counts {
        Counts {
            reads: self.reads.load(Ordering::Relaxed),
            writes: self.writes.load(Ordering::Relaxed),
        }
    }

    /// Makes a function that returns true if the program can read a message. The function does
    /// not keep the port open.
    pub fn message_test(&self) -> impl Fn() -> bool + Send + use<> {
        let shared = Arc::clone(&self.shared);
        move || lock(&shared.network).has_message()
    }

    /// Gives the text of a message to the trace.
    ///
    /// - `direction`: what the program did.
    /// - `unit`: the message.
    fn trace(&self, direction: &str, unit: &Unit) {
        if let Some(trace) = &self.trace {
            trace(format!("{direction} {unit}"));
        }
    }

    /// Does a command that writes. The controller ignores a block that is not a message.
    ///
    /// - `block`: the data of the command.
    pub fn write(&self, block: &[u8]) {
        self.writes.fetch_add(1, Ordering::Relaxed);
        let Some(unit) = Unit::read(self.format, block) else { return };
        self.trace("write", &unit);
        let mut action = None;
        self.shared.change(|network| action = network.receive(&unit));
        self.shared.written.notify_all();
        if let (Some(action), Some(caller)) = (action, self.caller()) {
            act(&caller, action);
        }
    }

    /// Does a command that reads. The buffer is empty if there is no message.
    ///
    /// - `block`: the buffer. The function replaces its contents.
    pub fn read(&self, block: &mut Vec<u8>) {
        self.reads.fetch_add(1, Ordering::Relaxed);
        block.clear();
        let unit = lock(&self.shared.network).take_message();
        if let Some(unit) = unit {
            self.trace("read", &unit);
            unit.write(self.format, block);
        }
    }
}

/// Does what the network wants for the terminal. After an error of the connection, the thread of
/// the port finds the end.
///
/// - `caller`: the client at the terminal.
/// - `action`: the function.
fn act(caller: &Caller, action: Action) {
    let tell = |text: String| {
        // The program itself controls the screen of a display.
        if caller.kind() == TerminalKind::Typewriter {
            let _ = caller.note(&text);
        }
    };
    match action {
        Action::Show { data, is_last } => drop(caller.send(&data, is_last)),
        Action::Welcome(address) => tell(format!("Connected to the network address {address:04X}")),
        Action::HangUp => {
            tell("The program ended the connection".to_owned());
            caller.close();
        }
    }
}
