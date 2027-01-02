// SPDX-License-Identifier: QPL-1.0

//! A channel subsystem with one device, for the tests.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use hh_channel::{
    ChannelMode, ChannelStatus, ChannelSubsystem, DeviceLine, Outcome, Request, Subchannel,
    UnitStatus,
};
use hh_controllers::{
    ConfigurationError, DiskServer, Environment, Groups, LinkServer, Location, Panel, Station,
    TerminalServer, create,
};
use hh_storage::{MainStorage, PAGE_SIZE};
use hh_text::CodePage;

/// The number of the device.
pub const DEVICE: u16 = 0x00C;
/// The address of the channel program.
const PROGRAM: u32 = 0x1000;
/// The address of the data that the first command uses.
const DATA: u32 = 0x2000;
/// The distance between the data of two commands.
const DISTANCE: u32 = 0x400;
/// The command flag for the next command.
const CHAIN: u8 = 0x40;
/// The flag for more data in the next command word.
const CHAIN_DATA: u8 = 0x80;
/// The flag that makes an incorrect length not an error.
const QUIET: u8 = 0x20;

/// A window that keeps the messages for the test.
#[derive(Clone, Default)]
pub struct Window(Arc<(Mutex<Vec<String>>, Condvar)>);

impl Window {
    /// Returns the messages, and removes them.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.0.lock().unwrap())
    }

    /// Waits until the window has a message.
    pub fn wait(&self) {
        let messages = self.0.0.lock().unwrap();
        drop(self.0.1.wait_while(messages, |messages| messages.is_empty()).unwrap());
    }
}

impl Station for Window {
    fn show(&self, line: &str) {
        self.0.0.lock().unwrap().push(line.to_owned());
        self.0.1.notify_all();
    }

    fn ask(&self) {
        self.show("?");
    }

    fn ring(&self) {
        self.show("!");
    }
}

/// One command of a channel program.
pub struct Step {
    code: u8,
    count: u16,
    data: Vec<u8>,
    flags: u8,
    /// The command at which the channel program continues.
    target: Option<u32>,
}

impl Step {
    /// Accepts an incorrect length.
    pub fn quiet(mut self) -> Self {
        self.flags |= QUIET;
        self
    }

    /// Continues the data with the next command word.
    pub fn chain_data(mut self) -> Self {
        self.flags |= CHAIN_DATA;
        self
    }
}

/// Makes a command that writes data.
///
/// - `code`: the command code.
/// - `data`: the data.
pub fn write(code: u8, data: &[u8]) -> Step {
    Step { code, count: data.len() as u16, data: data.to_vec(), flags: 0, target: None }
}

/// Makes a command that reads data.
///
/// - `code`: the command code.
/// - `count`: the number of bytes.
pub fn read(code: u8, count: u16) -> Step {
    Step { code, count, data: Vec::new(), flags: 0, target: None }
}

/// Makes a command without data. Its count is one, and an incorrect length is not an error.
///
/// - `code`: the command code.
pub fn control(code: u8) -> Step {
    write(code, &[0]).quiet()
}

/// Makes a command that continues the channel program at a different command.
///
/// - `target`: the position of that command.
pub fn jump(target: u32) -> Step {
    Step { code: 0x08, count: 1, data: Vec::new(), flags: 0, target: Some(target) }
}

/// The end of a channel program.
#[derive(Debug, PartialEq, Eq)]
pub struct End {
    pub unit: UnitStatus,
    pub channel: ChannelStatus,
    pub residual: u16,
}

/// The end of a channel program without an error.
pub const GOOD: End = End { unit: UnitStatus::COMPLETE, channel: ChannelStatus(0), residual: 0 };

/// Makes the end of a channel program that has an unusual status of the device. The last
/// command used all its data.
///
/// - `unit`: the status.
pub const fn ends(unit: UnitStatus) -> End {
    End { unit, ..GOOD }
}

/// The machine for a test.
pub struct Bench {
    storage: Arc<MainStorage>,
    channels: ChannelSubsystem,
    /// The subchannels of all devices, and the position of the one that the test uses.
    subchannels: Vec<Arc<Subchannel>>,
    current: usize,
    pub panel: Box<dyn Panel>,
    pub window: Window,
    pub terminals: TerminalServer,
    arrived: Arc<(Mutex<bool>, Condvar)>,
}

impl Bench {
    /// Makes a machine with one device.
    ///
    /// - `name`: the name of the device type.
    /// - `arguments`: the arguments of the device.
    pub fn new(name: &str, arguments: &[&str]) -> Self {
        Self::configure(name, arguments).unwrap()
    }

    /// Makes a machine with one device, or returns the error in the configuration.
    ///
    /// - `name`: the name of the device type.
    /// - `arguments`: the arguments of the device.
    pub fn configure(name: &str, arguments: &[&str]) -> Result<Self, ConfigurationError> {
        Self::group(name, arguments, 1)
    }

    /// Makes a machine with a group of devices, or returns the error in the configuration.
    ///
    /// - `name`: the name of the device type.
    /// - `arguments`: the arguments of the devices.
    /// - `count`: the number of devices.
    pub fn group(name: &str, arguments: &[&str], count: u16) -> Result<Self, ConfigurationError> {
        Self::with_disks(name, arguments, count, &DiskServer::default())
    }

    /// Makes a machine with a group of devices that uses a server for its disks.
    ///
    /// - `name`, `arguments`, `count`: see [`Bench::group`].
    /// - `disks`: the server.
    pub fn with_disks(
        name: &str,
        arguments: &[&str],
        count: u16,
        disks: &DiskServer,
    ) -> Result<Self, ConfigurationError> {
        let storage = Arc::new(MainStorage::new(16 * PAGE_SIZE).unwrap());
        // With S/370 channels, the program does not enable the subchannel.
        let channels = ChannelSubsystem::new(Arc::clone(&storage), ChannelMode::System370);
        let arrived = Arc::new((Mutex::new(false), Condvar::new()));
        let listener = Arc::clone(&arrived);
        channels.on_interruption(move || {
            *listener.0.lock().unwrap() = true;
            listener.1.notify_all();
        });
        let window = Window::default();
        let terminals = TerminalServer::new(<&CodePage>::default(), |_| None);
        let mut environment = Environment {
            page: <&CodePage>::default(),
            identifies_old_devices: false,
            station: &|| Box::new(window.clone()),
            terminals: &terminals,
            groups: &Groups::default(),
            links: &LinkServer::default(),
            disks,
            location: Location { number: DEVICE, ..Location::default() },
            tell: Arc::new({
                let window = window.clone();
                move |text| window.show(&text)
            }),
        };
        let arguments = arguments.iter().map(|&text| text.to_owned()).collect::<Vec<_>>();
        let mut subchannels = Vec::new();
        let mut panel = None;
        for index in 0..count {
            environment.location = Location { number: DEVICE + index, index, set: 0 };
            let line = DeviceLine::default();
            let device = create(name, &arguments, &line, &environment)?;
            let number = environment.location.number;
            subchannels.push(channels.attach(0, number, &line, device.unit).unwrap());
            panel = Some(device.panel);
        }
        let panel = panel.expect("the machine has a device");
        Ok(Self { storage, channels, subchannels, current: 0, panel, window, terminals, arrived })
    }

    /// Selects the device that the test uses.
    ///
    /// - `index`: the position of the device.
    pub fn select(&mut self, index: usize) {
        self.current = index;
    }

    /// Starts a channel program. The data of command `n` are at a fixed address.
    ///
    /// - `steps`: the commands.
    pub fn start(&self, steps: &[Step]) {
        for (index, step) in (0..).zip(steps) {
            let address = DATA + index * DISTANCE;
            self.storage.write(address.into(), &step.data).unwrap();
            let is_last = index as usize + 1 == steps.len();
            let chain = if is_last || step.flags & CHAIN_DATA != 0 { 0 } else { CHAIN };
            let address = step.target.map_or(address, |target| PROGRAM + 8 * target);
            let [_, a1, a2, a3] = address.to_be_bytes();
            let [c0, c1] = step.count.to_be_bytes();
            let word = [step.code, a1, a2, a3, step.flags | chain, 0, c0, c1];
            self.storage.write((PROGRAM + 8 * index).into(), &word).unwrap();
        }
        let request = Request { program: PROGRAM, ..Request::default() };
        assert_eq!(self.subchannels[self.current].start(&request), Outcome::Accepted);
    }

    /// Waits for an interruption, and returns the status.
    pub fn status(&self) -> End {
        loop {
            if let Some(interruption) = self.channels.accept_interruption(u32::MAX, Some(0)) {
                let status = interruption.subchannel.test().1.unwrap().status;
                return End { unit: status.unit, channel: status.channel, residual: status.count };
            }
            let flag = self.arrived.0.lock().unwrap();
            let limit = Duration::from_secs(20);
            let (mut flag, wait) =
                self.arrived.1.wait_timeout_while(flag, limit, |arrived| !*arrived).unwrap();
            assert!(!wait.timed_out(), "no interruption occurred");
            *flag = false;
        }
    }

    /// Runs a channel program, and returns its end.
    ///
    /// - `steps`: the commands.
    pub fn run(&self, steps: &[Step]) -> End {
        self.start(steps);
        self.status()
    }

    /// Ends the channel program that runs.
    pub fn halt(&self) {
        self.subchannels[self.current].halt();
    }

    /// Returns data that a command read.
    ///
    /// - `index`: the position of the command in the channel program.
    /// - `length`: the number of bytes.
    pub fn data(&self, index: u32, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        self.storage.read((DATA + index * DISTANCE).into(), &mut bytes).unwrap();
        bytes
    }

    /// Returns the sense data.
    ///
    /// - `length`: the number of bytes.
    pub fn sense(&self, length: u16) -> Vec<u8> {
        assert_eq!(self.run(&[read(0x04, length).quiet()]), GOOD);
        self.data(0, length.into())
    }
}

/// A file of the host for one test. The value removes the file when the test ends.
pub struct TestFile(PathBuf);

impl TestFile {
    /// Makes a file.
    ///
    /// - `name`: a name that no other test uses.
    /// - `data`: the data.
    pub fn new(name: &str, data: &[u8]) -> Self {
        let name = format!("hh-controllers-{name}-{}", std::process::id());
        let file = Self(std::env::temp_dir().join(name));
        fs::write(&file.0, data).unwrap();
        file
    }

    /// Returns the path.
    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    /// Returns the data as text.
    pub fn text(&self) -> String {
        String::from_utf8(fs::read(&self.0).unwrap()).unwrap()
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Converts text to the character set of the guest.
///
/// - `text`: the text.
pub fn guest(text: &str) -> Vec<u8> {
    let mut text = text.as_bytes().to_vec();
    <&CodePage>::default().encode(&mut text);
    text
}
