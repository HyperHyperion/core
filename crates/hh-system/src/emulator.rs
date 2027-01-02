// SPDX-License-Identifier: QPL-1.0

//! The running system.
//!
//! An [`Emulator`] connects the machine, its devices and the operator. Its functions have types.
//! [`Emulator::command`] accepts the same functions as text.

use std::error::Error;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError, Weak};
use std::time::{Duration, Instant};
use std::{fmt, fs, thread};

use hh_controllers::{Logo, TerminalServer};
use hh_machine::{Image, LoadError, LoadOptions, Machine, MachineError};
use hh_processor::signals::{Order, Response};
use hh_processor::system::System;
use hh_processor::{Exit, Observer};
use hh_service::{SendError, SystemIdentity};

use crate::automatic::AutomaticOperator;
use crate::config::{Action, DeviceConfig, MachineConfig, Step};
use crate::devices::{DeviceDefaults, Devices};
use crate::engine::Engine;
use crate::operator::{self, Context, Origin, Reply};
use crate::{
    CommandInfo, CpuInfo, DeviceAddress, DeviceError, DeviceInfo, Event, Extension, Listener,
    Registers, Symbols, settings,
};

/// The reason why the system cannot start.
#[derive(Debug)]
pub enum StartError {
    /// The machine cannot have these properties.
    Machine(MachineError),
    /// A property of the configuration is not correct.
    Property(String),
    /// The host cannot start a thread.
    Host(io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Machine(error) => error.fmt(f),
            Self::Property(text) => f.write_str(text),
            Self::Host(error) => write!(f, "the host cannot start a thread: {error}"),
        }
    }
}

impl Error for StartError {}

impl From<MachineError> for StartError {
    fn from(error: MachineError) -> Self {
        Self::Machine(error)
    }
}

/// The reason why a CPU did not do an order of the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderError {
    /// The machine has no CPU with this address.
    NoCpu(u16),
    /// The CPU did not complete the order before this one.
    Busy(u16),
    /// The CPU must be in the stopped state.
    NotStopped(u16),
}

impl fmt::Display for OrderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCpu(cpu) => write!(f, "CPU {cpu:02X} does not exist"),
            Self::Busy(cpu) => write!(f, "CPU {cpu:02X} did not complete the last order"),
            Self::NotStopped(cpu) => write!(f, "CPU {cpu:02X} is not stopped"),
        }
    }
}

impl Error for OrderError {}

/// The system ended, and thus a function is not possible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HasEnded;

impl fmt::Display for HasEnded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the system ended")
    }
}

impl Error for HasEnded {}

/// The data of a system that all its users share.
pub(crate) struct Shared {
    engine: Engine,
    pub(crate) guest: Arc<System>,
    pub(crate) devices: Arc<Devices>,
    pub(crate) symbols: Arc<Symbols>,
    /// All events go to this listener.
    pub(crate) operator: Arc<AutomaticOperator>,
    /// The current properties. The steps are only used at the start.
    config: Mutex<MachineConfig>,
    /// The guest can do operator commands.
    permits_guest_commands: AtomicBool,
    /// The address of the CPU for the commands of the operator.
    target: Mutex<u16>,
    begin: Instant,
    /// The system ends only one time.
    end: Once,
    /// See [`Emulator::extend`].
    pub(crate) extensions: Mutex<Vec<Weak<dyn Extension>>>,
}

/// A running system. All copies of this object control the same system.
#[derive(Clone)]
pub struct Emulator {
    shared: Arc<Shared>,
}

impl Emulator {
    /// Makes the machine with its properties. It has no devices yet.
    ///
    /// - `config`: the configuration.
    /// - `symbols`: the symbols for the commands and for the screens of the terminals.
    /// - `listener`: receives the news for the operator.
    pub fn new(
        config: &MachineConfig,
        symbols: Arc<Symbols>,
        listener: Arc<dyn Listener>,
    ) -> Result<Self, StartError> {
        let (operator, commands) = AutomaticOperator::new(listener);
        let operator = Arc::new(operator);
        let listener: Arc<dyn Listener> = operator.clone();
        let watcher = Watcher { system: Weak::new(), listener: Arc::clone(&listener) };
        let watcher = Arc::new(Mutex::new(watcher));
        let mut machine = Machine::new(watcher.clone())?;
        settings::configure(&mut machine, &MachineConfig::default(), config)
            .map_err(StartError::Property)?;
        let defaults = DeviceDefaults {
            page: settings::code_page(config).map_err(StartError::Property)?,
            identifies_old_devices: config.machine.legacy_sense_id.unwrap_or(false),
            terminal_address: settings::terminal_address(config),
        };

        let guest = Arc::clone(machine.shared_system());
        let window = Window { symbols: Arc::clone(&symbols), listener: Arc::clone(&listener) };
        guest.service.set_operator(Arc::new(window));
        let values = Arc::clone(&symbols);
        let terminals = TerminalServer::new(defaults.page, move |name| values.get(name));
        let devices = Devices::new(Arc::clone(&guest), listener, terminals, defaults);
        let devices = Arc::new(devices);
        devices.share_disks(settings::sharing_address(config).as_deref());
        let engine = Engine::start(machine).map_err(StartError::Host)?;
        let mut properties = config.clone();
        properties.steps.clear();
        let shared = Arc::new(Shared {
            engine,
            guest,
            devices,
            symbols,
            operator,
            config: Mutex::new(properties),
            permits_guest_commands: AtomicBool::new(false),
            target: Mutex::new(0),
            begin: Instant::now(),
            end: Once::new(),
            extensions: Mutex::default(),
        });
        watcher.lock().unwrap_or_else(PoisonError::into_inner).system = Arc::downgrade(&shared);
        serve_operator(Arc::downgrade(&shared), commands).map_err(StartError::Host)?;
        let emulator = Self { shared };
        if config.console.logo.is_some() {
            emulator.use_logo(config);
        }
        Ok(emulator)
    }

    /// Attaches the devices of a configuration and does its commands. If a step is not
    /// successful, the operator receives a message, and the next step follows. The result is
    /// the number of steps that were not successful.
    ///
    /// - `steps`: the steps.
    pub fn run_steps(&self, steps: &[Step]) -> usize {
        let mut failures = 0;
        for Step { place, action } in steps {
            let result = match action {
                Action::Attach(device) => self.attach_all(device),
                Action::Command(command) => self.command(command),
            };
            match result {
                Ok(lines) => lines.into_iter().for_each(|line| self.tell(Event::Message(line))),
                Err(error) => {
                    failures += 1;
                    self.tell(Event::Error(format!("{place}: {error}")));
                }
            }
        }
        failures
    }

    /// Returns the data that the functions of this crate use.
    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Gives an event to the operator.
    ///
    /// - `event`: the event.
    pub(crate) fn tell(&self, event: Event) {
        self.shared.operator.event(event);
    }

    /// Adds commands of a different part of the program. They exist until the extension drops.
    ///
    /// - `extension`: does the commands.
    pub fn extend(&self, extension: &Arc<dyn Extension>) {
        let mut extensions = self.shared.extensions.lock().unwrap_or_else(PoisonError::into_inner);
        extensions.push(Arc::downgrade(extension));
    }

    /// Returns the extensions.
    pub(crate) fn extensions(&self) -> Vec<Arc<dyn Extension>> {
        let extensions = self.shared.extensions.lock().unwrap_or_else(PoisonError::into_inner);
        extensions.iter().filter_map(Weak::upgrade).collect()
    }

    /// Returns the number of channel programs since the start of the system.
    pub fn channel_programs(&self) -> u64 {
        self.shared.guest.channels.started()
    }

    /// Returns the symbols.
    pub fn symbols(&self) -> &Symbols {
        &self.shared.symbols
    }

    /// Returns the time since the start of the system.
    pub fn uptime(&self) -> Duration {
        self.shared.begin.elapsed()
    }

    /// Returns the configuration with the changes of the operator. It does not contain the
    /// devices and the commands.
    pub fn properties(&self) -> MachineConfig {
        self.config().clone()
    }

    /// Locks the configuration.
    fn config(&self) -> MutexGuard<'_, MachineConfig> {
        self.shared.config.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets the guest do operator commands with the instruction `DIAGNOSE`, or prevents it.
    /// At the start, it is not permitted.
    ///
    /// - `is_permitted`: the new state.
    pub fn permit_guest_commands(&self, is_permitted: bool) {
        self.shared.permits_guest_commands.store(is_permitted, Ordering::Release);
    }

    /// Returns the address of the CPU for the commands of the operator.
    pub fn target(&self) -> u16 {
        *self.shared.target.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Selects the CPU for the commands of the operator.
    ///
    /// - `cpu`: the address of the CPU.
    pub fn set_target(&self, cpu: u16) -> Result<(), OrderError> {
        self.shared.guest.signals.is_operating(cpu).ok_or(OrderError::NoCpu(cpu))?;
        *self.shared.target.lock().unwrap_or_else(PoisonError::into_inner) = cpu;
        Ok(())
    }

    /// Does an operator command, and returns its response.
    ///
    /// - `line`: the command. A line that starts with the prefix of a console goes to that
    ///   console.
    pub fn command(&self, line: &str) -> Reply {
        Context::new(self.clone(), Origin::Operator).run(line)
    }

    /// Does a function with the full machine. The CPUs wait during the function. A function of
    /// this object must not be in the function, because it can also need the machine.
    ///
    /// - `function`: the function.
    pub fn with_machine<T: Send + 'static>(
        &self,
        function: impl FnOnce(&mut Machine) -> T + Send + 'static,
    ) -> Result<T, HasEnded> {
        self.shared.engine.with(function).ok_or(HasEnded)
    }

    /// Does an initial program load. See [`Machine::load`].
    ///
    /// - `device`: the device with the program.
    /// - `options`: see [`LoadOptions`].
    pub fn load(
        &self,
        device: DeviceAddress,
        options: LoadOptions,
    ) -> Result<Result<(), LoadError>, HasEnded> {
        self.with_machine(move |machine| machine.load(device.set, device.number, options))
    }

    /// Loads a program from files of the host, and starts it. See
    /// [`ProgramFiles::read`](crate::ProgramFiles::read).
    ///
    /// - `images`: the parts of the program.
    /// - `options`: see [`LoadOptions`].
    pub fn load_images(
        &self,
        images: Vec<Image>,
        options: LoadOptions,
    ) -> Result<Result<(), LoadError>, HasEnded> {
        self.with_machine(move |machine| machine.load_images(&images, options))
    }

    /// Describes the CPUs. They wait for a short time.
    pub fn cpus(&self) -> Result<Vec<CpuInfo>, HasEnded> {
        self.with_machine(|machine| CpuInfo::all(machine))
    }

    /// Returns the registers of a CPU. The CPUs wait for a short time.
    ///
    /// - `cpu`: the address of the CPU.
    pub fn registers(&self, cpu: u16) -> Result<Result<Registers, OrderError>, HasEnded> {
        self.with_machine(move |machine| {
            let processor = machine.cpus().get(usize::from(cpu));
            processor.map(|cpu| Registers::of(&**cpu)).ok_or(OrderError::NoCpu(cpu))
        })
    }

    /// Returns a description of all operator commands.
    pub fn commands(&self) -> Vec<CommandInfo> {
        let extensions = self.extensions();
        let added = extensions.iter().flat_map(|extension| extension.commands()).copied();
        operator::describe().into_iter().chain(added).collect()
    }

    /// Gives an order to a CPU. The CPU does it a short time after the function returns.
    ///
    /// - `cpu`: the address of the CPU.
    /// - `order`: the order.
    pub fn order(&self, cpu: u16, order: Order) -> Result<(), OrderError> {
        match self.shared.guest.signals.order(cpu, order) {
            Response::Accepted => Ok(()),
            Response::NotOperational => Err(OrderError::NoCpu(cpu)),
            Response::Busy => Err(OrderError::Busy(cpu)),
            Response::Status(_) => Err(OrderError::NotStopped(cpu)),
        }
    }

    /// Returns true if a CPU is not in the stopped state.
    ///
    /// - `cpu`: the address of the CPU.
    pub fn is_operating(&self, cpu: u16) -> Result<bool, OrderError> {
        self.shared.guest.signals.is_operating(cpu).ok_or(OrderError::NoCpu(cpu))
    }

    /// Presses the interrupt key.
    pub fn press_interrupt_key(&self) {
        self.shared.guest.press_interrupt_key();
    }

    /// Gives a command to the operating system, through the service processor.
    ///
    /// - `text`: the command.
    /// - `is_urgent`: the system must do this command before all others.
    pub fn send_command(&self, text: &str, is_urgent: bool) -> Result<(), SendError> {
        self.shared.guest.service.send_command(text, is_urgent)
    }

    /// Requests that the operating system shuts down. The system accepts this only if it told
    /// the service processor that it can do it.
    ///
    /// - `seconds`: the time that the system has for this.
    pub fn request_shutdown(&self, seconds: u16) -> Result<(), SendError> {
        self.shared.guest.service.request_shutdown(seconds)
    }

    /// Changes a property of the machine.
    ///
    /// - `name`: the name of the statement in a Hyperion file, such as `mainsize`.
    /// - `arguments`: its arguments.
    /// - `machine`: the machine.
    ///
    /// The result is `None` if there is no property with this name.
    pub(crate) fn change_property(
        &self,
        machine: &mut Machine,
        name: &str,
        arguments: &[&str],
    ) -> Option<Result<(), String>> {
        let mut config = self.config();
        let mut new = config.clone();
        if let Err(error) = new.set(name, arguments)? {
            return Some(Err(error));
        }
        Some(self.apply(machine, &config, &new).map(|()| *config = new))
    }

    /// Gives the changes of the properties to the parts of the system.
    ///
    /// - `machine`: the machine.
    /// - `old`, `new`: the properties before and after the change.
    fn apply(
        &self,
        machine: &mut Machine,
        old: &MachineConfig,
        new: &MachineConfig,
    ) -> Result<(), String> {
        let devices = &self.shared.devices;
        let page = settings::code_page(new)?;
        settings::configure(machine, old, new)?;
        devices.change_defaults(|defaults| {
            defaults.page = page;
            defaults.identifies_old_devices = new.machine.legacy_sense_id.unwrap_or(false);
            defaults.terminal_address = settings::terminal_address(new);
        });
        if old.console.logo != new.console.logo {
            self.use_logo(new);
        }
        let address = settings::terminal_address(new);
        if address != settings::terminal_address(old) && devices.has_server() {
            devices.open_terminals(&address);
        }
        let address = settings::sharing_address(new);
        if address != settings::sharing_address(old) {
            devices.share_disks(address.as_deref());
        }
        Ok(())
    }

    /// Shows the logo of the configuration on the terminals. If the file is not correct, the
    /// operator receives a message.
    ///
    /// - `config`: the configuration.
    fn use_logo(&self, config: &MachineConfig) {
        let logo = match &config.console.logo {
            None => Ok(Logo::default()),
            Some(path) => fs::read_to_string(path)
                .map_err(|error| error.to_string())
                .and_then(|text| text.parse::<Logo>().map_err(|error| error.to_string()))
                .map_err(|error| format!("the logo {}: {error}", path.display())),
        };
        match logo {
            Ok(logo) => self.shared.devices.terminals().set_logo(logo),
            Err(error) => self.tell(Event::Error(error)),
        }
    }

    /// Ends the system. The devices write their last changes to the files. If a different thread
    /// ends the system at the same time, this function waits for it. Do not call this from a
    /// [`Listener`].
    pub fn end(&self) {
        self.shared.end.call_once(|| {
            self.shared.engine.end();
            self.shared.devices.detach_all();
            self.tell(Event::Ended);
        });
    }
}

/// The functions for the devices.
impl Emulator {
    /// Adds a device. If a different emulator has the disk and does not answer, the system
    /// tries again later.
    ///
    /// - `address`: the device.
    /// - `device_type`: the name of the type, such as `3390`.
    /// - `arguments`: its arguments, such as the name of a file.
    pub fn attach(
        &self,
        address: DeviceAddress,
        device_type: &str,
        arguments: &[String],
    ) -> Result<(), DeviceError> {
        self.shared.devices.attach(address, 0, device_type, arguments)
    }

    /// Adds all devices of one statement. If a device is not correct, the function continues
    /// with the next one.
    ///
    /// - `config`: the statement.
    pub(crate) fn attach_all(&self, config: &DeviceConfig) -> Reply {
        let errors: Vec<_> = config
            .devices()
            .zip(0..)
            .filter_map(|((number, arguments), index)| {
                let address = DeviceAddress { set: config.numbers.channel_set, number };
                let result =
                    self.shared.devices.attach(address, index, &config.device_type, &arguments);
                let error = result.err()?;
                Some(format!("device {address} is not available: {error}"))
            })
            .collect();
        if errors.is_empty() { Ok(Vec::new()) } else { Err(errors.join("\n").into()) }
    }

    /// Removes a device.
    ///
    /// - `address`: the device.
    pub fn detach(&self, address: DeviceAddress) -> Result<(), DeviceError> {
        self.shared.devices.detach(address)
    }

    /// Puts a different medium into a device. The program does not see that the device was
    /// absent.
    ///
    /// - `address`: the device.
    /// - `arguments`: the new arguments, or `None` to use the old arguments again.
    pub fn reinitialize(
        &self,
        address: DeviceAddress,
        arguments: Option<Vec<String>>,
    ) -> Result<(), DeviceError> {
        self.shared.devices.reinitialize(address, arguments)
    }

    /// Returns a description of each device, in the sequence of their numbers.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.shared.devices.list()
    }

    /// Returns the command prefix of a console in the window of the operator.
    ///
    /// - `address`: the console.
    pub fn console_prefix(&self, address: DeviceAddress) -> Option<String> {
        self.shared.devices.prefix(address)
    }

    /// Types a line on a console in the window of the operator.
    ///
    /// - `line`: the line. It starts with the prefix of the console.
    pub fn enter(&self, line: &str) -> Result<(), DeviceError> {
        self.shared.devices.enter(line)
    }
}

/// Starts the thread that does the commands of the automatic operator. It ends when the system
/// does not exist anymore.
///
/// - `system`: the system.
/// - `commands`: the queue of the commands.
fn serve_operator(system: Weak<Shared>, commands: Receiver<String>) -> io::Result<()> {
    thread::Builder::new().name("operator".to_owned()).spawn(move || {
        for command in commands {
            let Some(shared) = system.upgrade() else { return };
            let emulator = Emulator { shared };
            // The rules do not apply to the responses, which could cause an endless loop.
            let tell = |event| emulator.shared.operator.listener().event(event);
            match emulator.command(&command) {
                Ok(lines) => lines.into_iter().map(Event::Message).for_each(tell),
                Err(error) => tell(Event::Error(error.to_string())),
            }
        }
    })?;
    Ok(())
}

/// Receives the news of the operating system from the service processor.
struct Window {
    symbols: Arc<Symbols>,
    listener: Arc<dyn Listener>,
}

impl hh_service::Operator for Window {
    fn message(&self, text: &str) {
        self.listener.event(Event::System(text.to_owned()));
    }

    fn identified(&self, system: &SystemIdentity) {
        let SystemIdentity { kind, name, group, level } = system;
        let level = format!("{level:X}");
        for (symbol, value) in
            [("SYSTYPE", kind), ("SYSNAME", name), ("SYSPLEX", group), ("SYSLEVEL", &level)]
        {
            self.symbols.define(symbol, value);
        }
        let text = format!(
            "the operating system is {kind}, level {level}, with the name {name:?} in the group \
             {group:?}"
        );
        self.listener.event(Event::Message(text));
    }

    fn changed(&self, is_active: bool) {
        let state = if is_active { "uses" } else { "does not use" };
        let text = format!("the operating system {state} the console of the service processor");
        self.listener.event(Event::Message(text));
    }
}

/// Receives the events of the CPUs.
struct Watcher {
    system: Weak<Shared>,
    listener: Arc<dyn Listener>,
}

impl Observer for Watcher {
    fn event(&mut self, _event: hh_processor::Event) {}

    fn command(&mut self, command: &str) -> Option<String> {
        let shared = self.system.upgrade()?;
        if !shared.permits_guest_commands.load(Ordering::Acquire) {
            return None;
        }
        let emulator = Emulator { shared };
        Some(match Context::new(emulator, Origin::Guest).run(command) {
            Ok(lines) => lines.join("\n"),
            Err(error) => error.to_string(),
        })
    }

    fn halted(&mut self, cpu: u16, reason: Exit, psw: &[u8]) {
        self.listener.event(Event::Halted { cpu, reason, psw: psw.to_vec() });
    }

    fn message(&mut self, text: &str) {
        self.listener.event(Event::Message(text.to_owned()));
    }
}
