// SPDX-License-Identifier: QPL-1.0

//! The devices of the machine, as the operator sees them.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use hh_channel::{DeviceLine, Outcome, UnitStatus};
use hh_controllers::{
    ConfigurationError, Device, DeviceClass, DiskServer, Environment, Groups, LinkServer, Location,
    Panel, PanelError, Station, TerminalServer, create,
};
use hh_processor::system::System;
use hh_text::CodePage;

use crate::{Event, Listener};

/// The first characters that select a console in the window of the operator, if the
/// configuration does not select one. Each console gets a different one.
const PREFIXES: &str = "/`=~@$%^&_:?0123456789";

/// The time that the program has to end its use of a device, before the operator changes it.
const PATIENCE: Duration = Duration::from_millis(500);

/// The time between two calls to a different emulator that does not answer.
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// The name of a device: its subchannel set and its number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceAddress {
    /// The subchannel set, 0 to 3.
    pub set: u8,
    /// The device number.
    pub number: u16,
}

impl FromStr for DeviceAddress {
    type Err = String;

    /// Reads a number such as `0190`, or a set and a number such as `1:0190`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (set, number) = text.split_once(':').unwrap_or(("0", text));
        let set = set.parse().ok().filter(|set| *set < 4);
        let is_number = (1..=4).contains(&number.len()) && !number.starts_with('+');
        let number = u16::from_str_radix(number, 16).ok().filter(|_| is_number);
        match (set, number) {
            (Some(set), Some(number)) => Ok(Self { set, number }),
            _ => Err(format!("\"{text}\" is not a device number, such as 0190")),
        }
    }
}

impl fmt::Display for DeviceAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{:04X}", self.set, self.number)
    }
}

/// The reason why the system did not do a function with a device.
#[derive(Debug)]
pub enum DeviceError {
    /// The machine has no device with this number.
    Missing(DeviceAddress),
    /// The machine already has a device with this number.
    Exists(DeviceAddress),
    /// The machine cannot have more devices.
    Full,
    /// The program uses the device, or it did not accept an interruption.
    Busy(DeviceAddress),
    /// A different console in the window of the operator has the same prefix.
    PrefixInUse(String),
    /// No console in the window of the operator has the prefix of the line.
    NoConsole,
    /// The configuration of the device is not correct.
    Configuration(ConfigurationError),
    /// The device did not do the function.
    Panel(PanelError),
    /// The host has no more threads.
    Host(io::Error),
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(address) => write!(f, "device {address} does not exist"),
            Self::Exists(address) => write!(f, "device {address} exists already"),
            Self::Full => f.write_str("the machine cannot have more devices"),
            Self::Busy(address) => {
                write!(f, "the program uses device {address}, or it has an interruption")
            }
            Self::PrefixInUse(prefix) => {
                write!(f, "a different console already uses the command prefix {prefix:?}")
            }
            Self::NoConsole => f.write_str("no console has this command prefix"),
            Self::Configuration(error) => error.fmt(f),
            Self::Panel(error) => error.fmt(f),
            Self::Host(error) => error.fmt(f),
        }
    }
}

impl Error for DeviceError {}

impl From<ConfigurationError> for DeviceError {
    fn from(error: ConfigurationError) -> Self {
        Self::Configuration(error)
    }
}

impl From<PanelError> for DeviceError {
    fn from(error: PanelError) -> Self {
        Self::Panel(error)
    }
}

/// The description of a device, for a list of devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The name of the device.
    pub address: DeviceAddress,
    /// The class.
    pub class: DeviceClass,
    /// The name of the device type, such as `3390`.
    pub device_type: String,
    /// The medium, the options and the state.
    pub description: String,
    /// The program enabled the subchannel. In S/370, this is always true.
    pub is_enabled: bool,
    /// The command prefix of a console in the window of the operator.
    pub prefix: Option<String>,
}

/// A device that the machine has.
struct Attached {
    /// See [`Location::index`].
    index: u16,
    device_type: String,
    arguments: Vec<String>,
    panel: Box<dyn Panel>,
    line: DeviceLine,
    /// The text before each line for this device, if it is a console in the window of the
    /// operator.
    prefix: Option<String>,
}

/// The properties of a device that a different emulator has and that is not available yet.
#[derive(Clone)]
struct Waiting {
    /// See [`Location::index`].
    index: u16,
    device_type: String,
    arguments: Vec<String>,
}

/// A device that is not a part of the machine yet.
struct NewDevice {
    device: Device,
    /// The device is a console in the window of the operator.
    uses_window: bool,
}

/// The properties that all new devices use.
#[derive(Clone)]
pub(crate) struct DeviceDefaults {
    /// See [`Environment::page`].
    pub page: &'static CodePage,
    /// See [`Environment::identifies_old_devices`].
    pub identifies_old_devices: bool,
    /// The address of the server for the terminals.
    pub terminal_address: String,
}

/// The devices of the machine.
pub(crate) struct Devices {
    guest: Arc<System>,
    listener: Arc<dyn Listener>,
    /// The server starts when the machine gets its first terminal.
    terminals: TerminalServer,
    has_server: OnceLock<()>,
    groups: Groups,
    links: LinkServer,
    /// Gives the disks to other emulators.
    disks: DiskServer,
    defaults: Mutex<DeviceDefaults>,
    table: Mutex<BTreeMap<DeviceAddress, Attached>>,
    /// Only one thread at a time makes new devices.
    attaching: Mutex<()>,
    /// The devices that wait for a different emulator. It is `None` after the end of the system.
    waiting: Mutex<Option<BTreeMap<DeviceAddress, Waiting>>>,
    /// A thread tries to add the devices that wait. Only the owner of `waiting` changes this.
    is_trying: AtomicBool,
}

impl Devices {
    /// Makes a machine without devices.
    ///
    /// - `guest`: the data that the CPUs and the channels share.
    /// - `listener`: receives the lines that a program prints on a console.
    /// - `terminals`: the server for the terminals.
    /// - `defaults`: see [`DeviceDefaults`].
    pub(crate) fn new(
        guest: Arc<System>,
        listener: Arc<dyn Listener>,
        terminals: TerminalServer,
        defaults: DeviceDefaults,
    ) -> Self {
        let (defaults, table) = (Mutex::new(defaults), Mutex::default());
        Self {
            guest,
            listener,
            terminals,
            has_server: OnceLock::new(),
            groups: Groups::default(),
            links: LinkServer::default(),
            disks: DiskServer::default(),
            defaults,
            table,
            attaching: Mutex::default(),
            waiting: Mutex::new(Some(BTreeMap::new())),
            is_trying: AtomicBool::new(false),
        }
    }

    /// Returns the server for the terminals.
    pub(crate) fn terminals(&self) -> &TerminalServer {
        &self.terminals
    }

    /// Changes the properties for the devices that the system makes from now on.
    ///
    /// - `change`: changes the properties.
    pub(crate) fn change_defaults(&self, change: impl FnOnce(&mut DeviceDefaults)) {
        change(&mut self.defaults.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Locks the table of the devices.
    fn table(&self) -> MutexGuard<'_, BTreeMap<DeviceAddress, Attached>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does a function with a device.
    ///
    /// - `address`: the device.
    /// - `function`: the function.
    fn with<T>(
        &self,
        address: DeviceAddress,
        function: impl FnOnce(&Attached) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        self.table().get(&address).ok_or(DeviceError::Missing(address)).and_then(function)
    }

    /// Makes a device. The caller must connect it to the channel subsystem.
    ///
    /// - `address`: the device.
    /// - `index`: see [`Location::index`].
    /// - `device_type`: the name of the type.
    /// - `arguments`: its arguments.
    /// - `line`: a new line.
    fn create(
        &self,
        address: DeviceAddress,
        index: u16,
        device_type: &str,
        arguments: &[String],
        line: &DeviceLine,
    ) -> Result<NewDevice, ConfigurationError> {
        let defaults = self.defaults.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let uses_window = Cell::new(false);
        let station = || -> Box<dyn Station> {
            uses_window.set(true);
            Box::new(Window { device: address, listener: Arc::clone(&self.listener) })
        };
        let environment = Environment {
            page: defaults.page,
            identifies_old_devices: defaults.identifies_old_devices,
            station: &station,
            terminals: &self.terminals,
            groups: &self.groups,
            links: &self.links,
            disks: &self.disks,
            location: Location { set: address.set, number: address.number, index },
            tell: Arc::new({
                let listener = Arc::clone(&self.listener);
                move |text| listener.event(Event::Message(format!("device {address}: {text}")))
            }),
        };
        let device = create(device_type, arguments, line, &environment)?;
        let uses_window = uses_window.get();
        let is_terminal =
            matches!(device.panel.class(), DeviceClass::Console | DeviceClass::Display);
        if is_terminal && !uses_window && self.has_server.get().is_none() {
            self.open_terminals(&defaults.terminal_address);
        }
        Ok(NewDevice { device, uses_window })
    }

    /// Accepts clients for the terminals, and tells the operator the address.
    ///
    /// - `address`: the address.
    pub(crate) fn open_terminals(&self, address: &str) {
        let _ = self.has_server.set(());
        self.listener.event(match self.terminals.open(address) {
            Ok(_) => Event::Message(format!("terminals can connect to {address}")),
            Err(error) => Event::Error(format!("terminals cannot connect to {address}: {error}")),
        });
    }

    /// Starts or stops the server that gives the disks to other emulators.
    ///
    /// - `address`: the address, or `None` to stop the server.
    pub(crate) fn share_disks(&self, address: Option<&str>) {
        let Some(address) = address else { return self.disks.close() };
        self.listener.event(match self.disks.open(address) {
            Ok(_) => Event::Message(format!("other systems can use the disks at {address}")),
            Err(error) => {
                Event::Error(format!("other systems cannot use the disks at {address}: {error}"))
            }
        });
    }

    /// Returns true if the server for the terminals started.
    pub(crate) fn has_server(&self) -> bool {
        self.has_server.get().is_some()
    }

    /// Locks the devices that wait for a different emulator.
    fn waiting(&self) -> MutexGuard<'_, Option<BTreeMap<DeviceAddress, Waiting>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a device to the machine. If a different emulator has the device and does not answer,
    /// the operator receives a message, and the system tries again until it is successful.
    ///
    /// - `address`: the device.
    /// - `index`: see [`Location::index`].
    /// - `device_type`: the name of the type, such as `3390`.
    /// - `arguments`: its arguments.
    pub(crate) fn attach(
        self: &Arc<Self>,
        address: DeviceAddress,
        index: u16,
        device_type: &str,
        arguments: &[String],
    ) -> Result<(), DeviceError> {
        if self.waiting().as_ref().is_some_and(|waiting| waiting.contains_key(&address)) {
            return Err(DeviceError::Exists(address));
        }
        let new =
            Waiting { index, device_type: device_type.to_owned(), arguments: arguments.to_vec() };
        match self.attach_now(address, &new) {
            Err(DeviceError::Configuration(error @ ConfigurationError::Unreachable { .. })) => {
                self.wait_for(address, new).map_err(DeviceError::Host)?;
                let text = format!("device {address} waits: {error}. The system tries again");
                self.listener.event(Event::Message(text));
                Ok(())
            }
            result => result,
        }
    }

    /// Adds a device to the devices that wait for a different emulator.
    ///
    /// - `address`: the device.
    /// - `device`: its properties.
    fn wait_for(self: &Arc<Self>, address: DeviceAddress, device: Waiting) -> io::Result<()> {
        let mut waiting = self.waiting();
        // The system possibly ends at the same time.
        let Some(devices) = waiting.as_mut() else { return Ok(()) };
        if !self.is_trying.load(Ordering::Relaxed) {
            let this = Arc::downgrade(self);
            thread::Builder::new().name("remote devices".to_owned()).spawn(move || {
                loop {
                    thread::sleep(RETRY_INTERVAL);
                    if !this.upgrade().is_some_and(|devices| devices.attach_waiting()) {
                        return;
                    }
                }
            })?;
            self.is_trying.store(true, Ordering::Relaxed);
        }
        devices.insert(address, device);
        Ok(())
    }

    /// Tries to add the devices that wait for a different emulator. The result is false if no
    /// device waits anymore.
    fn attach_waiting(&self) -> bool {
        let addresses: Vec<_> =
            self.waiting().iter().flat_map(|devices| devices.keys().copied()).collect();
        for address in addresses {
            // The operator can remove the device at the same time.
            let device = self.waiting().as_ref().and_then(|devices| devices.get(&address).cloned());
            let Some(device) = device else { continue };
            let event = match self.attach_now(address, &device) {
                Err(DeviceError::Configuration(ConfigurationError::Unreachable { .. })) => continue,
                Ok(()) => Event::Message(format!("device {address} is available now")),
                Err(error) => Event::Error(format!("device {address} is not available: {error}")),
            };
            let was_waiting = self.waiting().as_mut().and_then(|devices| devices.remove(&address));
            if was_waiting.is_some() {
                self.listener.event(event);
            } else {
                // The operator removed it while the system made the device.
                let _ = self.detach(address);
            }
        }
        let waiting = self.waiting();
        let must_continue = waiting.as_ref().is_some_and(|devices| !devices.is_empty());
        self.is_trying.store(must_continue, Ordering::Relaxed);
        must_continue
    }

    /// Adds a device to the machine.
    ///
    /// - `address`: the device.
    /// - `new`: its properties.
    fn attach_now(&self, address: DeviceAddress, new: &Waiting) -> Result<(), DeviceError> {
        let Waiting { index, device_type, arguments } = new.clone();
        let _attaching = self.attaching.lock().unwrap_or_else(PoisonError::into_inner);
        if self.table().contains_key(&address) {
            return Err(DeviceError::Exists(address));
        }
        // A different emulator can be slow. Thus the table is free during this.
        let line = DeviceLine::default();
        let NewDevice { device, uses_window } =
            self.create(address, index, &device_type, &arguments, &line)?;
        let Device { unit, panel } = device;
        let mut table = self.table();
        let prefix = if uses_window { Some(choose_prefix(&table, &*panel)?) } else { None };
        let channels = &self.guest.channels;
        channels.attach(address.set, address.number, &line, unit).ok_or(DeviceError::Full)?;
        table.insert(address, Attached { index, device_type, arguments, panel, line, prefix });
        Ok(())
    }

    /// Removes a device from the machine.
    ///
    /// - `address`: the device.
    pub(crate) fn detach(&self, address: DeviceAddress) -> Result<(), DeviceError> {
        if self.waiting().as_mut().and_then(|devices| devices.remove(&address)).is_some() {
            return Ok(());
        }
        let old = self.table().remove(&address).ok_or(DeviceError::Missing(address))?;
        self.guest.channels.detach(address.set, address.number);
        drop(old);
        Ok(())
    }

    /// Removes all devices. Thus their last changes go to the files.
    pub(crate) fn detach_all(&self) {
        *self.waiting() = None;
        // No other system must keep a disk while it closes.
        self.disks.close();
        let _attaching = self.attaching.lock().unwrap_or_else(PoisonError::into_inner);
        let addresses: Vec<_> = self.table().keys().copied().collect();
        for address in addresses {
            // A different thread can remove the device at the same time.
            let _ = self.detach(address);
        }
        self.terminals.close();
    }

    /// Puts a different medium into a device. The program does not see that the device was
    /// absent. If the new medium is not correct, the device gets its old medium again.
    ///
    /// - `address`: the device.
    /// - `arguments`: the new arguments, or `None` to use the old arguments again.
    pub(crate) fn reinitialize(
        &self,
        address: DeviceAddress,
        arguments: Option<Vec<String>>,
    ) -> Result<(), DeviceError> {
        let begin = Instant::now();
        let mut table = self.table();
        let old = table.get_mut(&address).ok_or(DeviceError::Missing(address))?;
        let arguments = arguments.unwrap_or_else(|| old.arguments.clone());
        loop {
            let new_line = DeviceLine::default();
            let exchanged =
                self.guest.channels.exchange(address.set, address.number, &new_line, |unit| {
                    // The old device must close its files before the new one opens them.
                    *unit = None;
                    let new =
                        self.create(address, old.index, &old.device_type, &arguments, &new_line);
                    let (new, error) = match new {
                        Ok(new) => (Some(new), None),
                        Err(error) => {
                            let old = self.create(
                                address,
                                old.index,
                                &old.device_type,
                                &old.arguments,
                                &new_line,
                            );
                            (old.ok(), Some(error))
                        }
                    };
                    let panel = new.map(|NewDevice { device, .. }| {
                        *unit = Some(device.unit);
                        device.panel
                    });
                    (panel, error)
                });
            let Some((panel, error)) = exchanged else {
                if begin.elapsed() > PATIENCE {
                    return Err(DeviceError::Busy(address));
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            let Some(panel) = panel else {
                table.remove(&address);
                self.guest.channels.detach(address.set, address.number);
                let text = format!(
                    "device {address} does not exist anymore, because its old \
                                    medium is not available"
                );
                self.listener.event(Event::Error(text));
                return Err(error.map_or(DeviceError::Missing(address), DeviceError::from));
            };
            (old.panel, old.line) = (panel, new_line);
            if let Some(error) = error {
                return Err(error.into());
            }
            old.arguments = arguments;
            if matches!(
                old.panel.class(),
                DeviceClass::CardReader
                    | DeviceClass::CardPunch
                    | DeviceClass::Printer
                    | DeviceClass::Tape
            ) {
                // The program can wait for a device that needs the operator.
                old.line.present(UnitStatus::DEVICE_END);
            }
            return Ok(());
        }
    }

    /// Returns a description of each device, in the sequence of their numbers.
    pub(crate) fn list(&self) -> Vec<DeviceInfo> {
        self.table()
            .iter()
            .map(|(&address, device)| DeviceInfo {
                address,
                class: device.panel.class(),
                device_type: device.device_type.to_ascii_uppercase(),
                description: device.panel.describe(),
                is_enabled: device.line.subchannel().is_some_and(|other| other.is_enabled()),
                prefix: device.prefix.clone(),
            })
            .collect()
    }

    /// Returns the command prefix of a console in the window of the operator.
    ///
    /// - `address`: the console.
    pub(crate) fn prefix(&self, address: DeviceAddress) -> Option<String> {
        self.table().get(&address)?.prefix.clone()
    }

    /// Starts a printer or a punch after a stop.
    ///
    /// - `address`: the device.
    pub(crate) fn start(&self, address: DeviceAddress) -> Result<(), DeviceError> {
        self.with(address, |device| Ok(device.panel.start()?))
    }

    /// Stops a printer or a punch.
    ///
    /// - `address`: the device.
    pub(crate) fn stop(&self, address: DeviceAddress) -> Result<(), DeviceError> {
        self.with(address, |device| Ok(device.panel.stop()?))
    }

    /// Gives the status "attention" of a device to the program.
    ///
    /// - `address`: the device.
    pub(crate) fn request_attention(&self, address: DeviceAddress) -> Result<(), DeviceError> {
        self.with(address, |device| match device.line.present(UnitStatus::ATTENTION) {
            Outcome::Accepted => Ok(()),
            _ => Err(DeviceError::Busy(address)),
        })
    }

    /// Types a line on the console whose prefix is at the start of the line.
    ///
    /// - `line`: the line with its prefix.
    pub(crate) fn enter(&self, line: &str) -> Result<(), DeviceError> {
        let table = self.table();
        let found = table.values().find_map(|device| {
            let rest = line.strip_prefix(device.prefix.as_ref()?)?;
            Some((rest, &device.panel))
        });
        let (rest, panel) = found.ok_or(DeviceError::NoConsole)?;
        Ok(panel.enter(rest)?)
    }
}

/// Returns the prefix of a new console in the window of the operator.
///
/// - `table`: the devices of the machine.
/// - `panel`: the new console.
fn choose_prefix(
    table: &BTreeMap<DeviceAddress, Attached>,
    panel: &dyn Panel,
) -> Result<String, DeviceError> {
    // A prefix that starts with a different prefix is also not clear.
    let is_free = |new: &str| {
        let mut used = table.values().filter_map(|device| device.prefix.as_deref());
        used.all(|old| !old.starts_with(new) && !new.starts_with(old))
    };
    match panel.command_prefix() {
        Some(prefix) if is_free(prefix) => Ok(prefix.to_owned()),
        Some(prefix) => Err(DeviceError::PrefixInUse(prefix.to_owned())),
        None => PREFIXES
            .chars()
            .map(String::from)
            .find(|prefix| is_free(prefix))
            .ok_or(DeviceError::NoConsole),
    }
}

/// A console in the window of the operator.
struct Window {
    device: DeviceAddress,
    listener: Arc<dyn Listener>,
}

impl Station for Window {
    fn show(&self, line: &str) {
        self.listener.event(Event::Printed { device: self.device, text: line.to_owned() });
    }

    fn ask(&self) {
        self.listener.event(Event::Asked { device: self.device });
    }

    fn ring(&self) {
        self.listener.event(Event::Rang { device: self.device });
    }
}
