// SPDX-License-Identifier: QPL-1.0
// CHANNEL.C    (C) Copyright Roger Bowler,    1999-2012
//              (C) Copyright Jan Jaeger,      1999-2012
//              (C) Copyright Mark L. Gaubatz, 2010, 2013
//              (C) and others 2013-2023
//      (C) Copyright Jan Jaeger, 1999-2012
//      (C) Copyright Mark L. Gaubatz, 2010, 2013
// CONFIG.C     (C) Copyright Jan Jaeger, 2000-2012
//              (C) and others 2013-2023
// Translated to Rust from channel.c and config.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The channel subsystem: all subchannels of a machine.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use hh_storage::{KeyBlock, MainStorage};

use crate::channel_set::ChannelSets;
use crate::control_unit::ControlUnit;
use crate::interruption::{Interruptions, SubchannelId, Waiting};
use crate::measurement::Measurement;
use crate::path_control::{PathControl, PathFlags};
use crate::report::Reports;
use crate::request::{Request, RequestFlags};
use crate::subchannel::{Accepted, DeviceLine, Subchannel};
use crate::view::View;
use crate::workers::Workers;

/// The type of the channels. It depends on the architecture of the CPUs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChannelMode {
    /// The channels of S/370. The program selects a device with its number.
    System370,
    /// The channel subsystem of ESA/390. Data addresses have 31 bits.
    Esa390,
    /// The channel subsystem of z/Architecture. Data addresses can have 64 bits.
    ZArchitecture,
}

impl ChannelMode {
    /// Returns true if the program selects a device with a subchannel.
    pub(crate) fn has_subchannels(self) -> bool {
        self != Self::System370
    }

    /// Returns the size of the block that one storage key controls.
    fn key_block(self) -> KeyBlock {
        if self == Self::System370 { KeyBlock::TwoK } else { KeyBlock::FourK }
    }

    /// Returns the number of bytes that a channel program can address.
    fn addressable(self) -> u64 {
        if self == Self::ZArchitecture { u64::MAX } else { 1 << 31 }
    }
}

/// The data that all subchannels share.
pub(crate) struct Shared {
    /// See [`ChannelSubsystem::set_storage`].
    storage: RwLock<Arc<MainStorage>>,
    pub(crate) workers: Workers,
    pub(crate) interruptions: Interruptions,
    mode: AtomicU8,
    /// See [`ChannelSubsystem::set_address_limit`].
    address_limit: AtomicU64,
    /// See [`ChannelSubsystem::set_measurement`].
    pub(crate) measurement: Measurement,
    reports: Reports,
    /// See [`ChannelSubsystem::is_busy`].
    running: AtomicUsize,
    /// See [`ChannelSubsystem::started`].
    pub(crate) started: AtomicU64,
    /// See [`ChannelSubsystem::on_interruption`].
    listener: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Shared {
    /// Returns the type of the channels.
    pub(crate) fn mode(&self) -> ChannelMode {
        match self.mode.load(Ordering::Acquire) {
            0 => ChannelMode::System370,
            1 => ChannelMode::Esa390,
            _ => ChannelMode::ZArchitecture,
        }
    }

    /// Adds an interruption to the queue, and tells the CPUs about it.
    ///
    /// - `entry`: the subchannel.
    pub(crate) fn add_interruption(&self, entry: Waiting) {
        if self.interruptions.add(entry) {
            self.call_listener();
        }
    }

    /// Tells the CPUs that the state changed.
    fn call_listener(&self) {
        if let Some(listener) = self.listener.get() {
            listener();
        }
    }

    /// Gives a channel program to a host thread.
    ///
    /// - `priority`: the priority. A large number is first.
    /// - `program`: runs the channel program.
    pub(crate) fn submit(self: &Arc<Self>, priority: u16, program: impl FnOnce() + Send + 'static) {
        self.running.fetch_add(1, Ordering::AcqRel);
        let shared = Arc::clone(self);
        self.workers.submit(priority, move || {
            program();
            if shared.running.fetch_sub(1, Ordering::AcqRel) == 1 {
                shared.call_listener();
            }
        });
    }

    /// Returns main storage.
    pub(crate) fn storage(&self) -> Arc<MainStorage> {
        Arc::clone(&self.storage.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Returns the access of a channel program to main storage.
    ///
    /// - `storage`: main storage.
    /// - `request`: the operation request block.
    /// - `path`: the path management control word, which contains the limit mode.
    pub(crate) fn view<'a>(
        &self,
        storage: &'a MainStorage,
        request: &Request,
        path: &PathControl,
    ) -> View<'a> {
        let mode = self.mode();
        let mut addresses = 0..storage.size().min(mode.addressable());
        if request.flags.contains(RequestFlags::ADDRESS_LIMIT) {
            let limit = self.address_limit.load(Ordering::Acquire);
            if path.flags.contains(PathFlags::LIMIT_LOW) {
                addresses.start = limit;
            }
            if path.flags.contains(PathFlags::LIMIT_HIGH) {
                addresses.end = addresses.end.min(limit);
            }
        }
        View { storage, key_block: mode.key_block(), key: request.key(), addresses }
    }
}

/// An I/O interruption that a CPU accepted.
#[derive(Clone)]
pub struct Interruption {
    /// The subchannel. The program must test it before it gets the next interruption.
    pub subchannel: Arc<Subchannel>,
    /// The parameter of the program.
    pub parameter: u32,
    /// The interruption subclass, or the channel number in S/370.
    pub class: u8,
    /// The interruption tells about data queues. The program does not test the subchannel.
    pub is_for_queues: bool,
}

/// The subchannels, in the sequence of their numbers, and the devices.
#[derive(Default)]
struct Directory {
    subchannels: BTreeMap<SubchannelId, Arc<Subchannel>>,
    devices: BTreeMap<(u8, u16), SubchannelId>,
}

/// The channel subsystem. All CPUs of the machine use it at the same time.
pub struct ChannelSubsystem {
    shared: Arc<Shared>,
    directory: RwLock<Directory>,
    /// The CPUs that use the channel sets. Only S/370 has channel sets.
    pub sets: ChannelSets,
}

impl fmt::Debug for ChannelSubsystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelSubsystem")
            .field("mode", &self.mode())
            .field("sets", &self.sets)
            .finish_non_exhaustive()
    }
}

impl ChannelSubsystem {
    /// Makes a channel subsystem without devices.
    ///
    /// - `storage`: the main storage of the machine.
    /// - `mode`: the type of the channels.
    pub fn new(storage: Arc<MainStorage>, mode: ChannelMode) -> Self {
        let shared = Shared {
            storage: RwLock::new(storage),
            workers: Workers::default(),
            interruptions: Interruptions::default(),
            mode: AtomicU8::new(mode as u8),
            address_limit: AtomicU64::new(0),
            measurement: Measurement::default(),
            reports: Reports::default(),
            running: AtomicUsize::new(0),
            started: AtomicU64::new(0),
            listener: OnceLock::new(),
        };
        Self {
            shared: Arc::new(shared),
            directory: RwLock::default(),
            sets: ChannelSets::default(),
        }
    }

    /// Returns the number of channel programs since the start of the system.
    pub fn started(&self) -> u64 {
        self.shared.started.load(Ordering::Relaxed)
    }

    /// Changes the type of the channels. A channel program that runs continues with its
    /// storage addresses.
    ///
    /// - `mode`: the type of the channels.
    pub fn set_mode(&self, mode: ChannelMode) {
        self.shared.mode.store(mode as u8, Ordering::Release);
    }

    /// Returns the type of the channels.
    pub fn mode(&self) -> ChannelMode {
        self.shared.mode()
    }

    /// Replaces main storage. Reset the channel subsystem before, because a channel program
    /// that runs continues to use the old storage.
    ///
    /// - `storage`: the new main storage.
    pub fn set_storage(&self, storage: Arc<MainStorage>) {
        *self.shared.storage.write().unwrap_or_else(PoisonError::into_inner) = storage;
    }

    /// Returns true if a channel program runs or waits for a host thread. Before the result
    /// becomes false, the interruptions of the channel programs are in the queue.
    pub fn is_busy(&self) -> bool {
        self.shared.running.load(Ordering::Acquire) != 0
    }

    /// Sets the address that divides storage for the limit modes of the subchannels.
    ///
    /// - `limit`: the address.
    pub fn set_address_limit(&self, limit: u64) {
        self.shared.address_limit.store(limit, Ordering::Release);
    }

    /// Supplies a function that the channel subsystem calls when there is a new interruption,
    /// and when [`ChannelSubsystem::is_busy`] becomes false. The function must not wait, and it
    /// must not use the channel subsystem. If it uses a lock, a caller of the channel subsystem
    /// must not hold the same lock. Only the first call has an effect.
    ///
    /// - `listener`: the function.
    pub fn on_interruption(&self, listener: impl Fn() + Send + Sync + 'static) {
        // A second listener is an error of the caller that has no effect on the first one.
        let _ = self.shared.listener.set(Box::new(listener));
    }

    /// Adds a device. If a device with the same number exists, the new one replaces it. The
    /// function returns `None` if the subchannel set is full.
    ///
    /// - `set`: the subchannel set, 0 to 3.
    /// - `device`: the device number.
    /// - `line`: the line that the device uses to ask for attention. A new device must have a
    ///   new line.
    /// - `unit`: the control unit with the device.
    pub fn attach(
        &self,
        set: u8,
        device: u16,
        line: &DeviceLine,
        unit: Box<dyn ControlUnit>,
    ) -> Option<Arc<Subchannel>> {
        let subchannel = self.subchannel_for(set, device)?;
        let is_new = subchannel.connect(line);
        debug_assert!(is_new, "the line belongs to a different subchannel");
        subchannel.set_unit(Some((device, unit)));
        self.report_device(&subchannel);
        Some(subchannel)
    }

    /// Exchanges the control unit of a device, but keeps the state of the subchannel. Thus the
    /// operator can put a different medium into a device that the program uses. The result is
    /// `None` if there is no device with this number, or if the device is busy.
    ///
    /// - `set`: the subchannel set.
    /// - `device`: the device number.
    /// - `line`: the line that the new control unit uses. It must be new.
    /// - `exchange`: removes the old control unit and puts a new one in its place. If it puts
    ///   none, the caller must detach the device.
    pub fn exchange<T>(
        &self,
        set: u8,
        device: u16,
        line: &DeviceLine,
        exchange: impl FnOnce(&mut Option<Box<dyn ControlUnit>>) -> T,
    ) -> Option<T> {
        let subchannel = self.find_device(set, device)?;
        let result = subchannel.exchange_unit(exchange)?;
        let is_new = subchannel.connect(line);
        debug_assert!(is_new, "the line belongs to a different subchannel");
        Some(result)
    }

    /// Returns the subchannel for a device number, and makes it if necessary. It returns `None`
    /// if the subchannel set is full.
    ///
    /// - `set`: the subchannel set.
    /// - `device`: the device number.
    fn subchannel_for(&self, set: u8, device: u16) -> Option<Arc<Subchannel>> {
        let mut directory = self.directory.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = directory.devices.get(&(set, device)) {
            return directory.subchannels.get(id).cloned();
        }
        let whole_set = SubchannelId { set, number: 0 }..=SubchannelId { set, number: u16::MAX };
        let last = directory.subchannels.range(whole_set).next_back();
        let number = last.map_or(Some(0), |(id, _)| id.number.checked_add(1))?;
        let id = SubchannelId { set, number };
        let subchannel = Subchannel::new(id, Arc::clone(&self.shared));
        directory.subchannels.insert(id, Arc::clone(&subchannel));
        directory.devices.insert((set, device), id);
        Some(subchannel)
    }

    /// Removes a device. It returns false if there is no device with this number. The
    /// subchannel stays, and a new device with the same number uses it again.
    ///
    /// - `set`: the subchannel set.
    /// - `device`: the device number.
    pub fn detach(&self, set: u8, device: u16) -> bool {
        let found = self.find_device(set, device);
        if let Some(subchannel) = &found {
            subchannel.set_unit(None);
            self.report_device(subchannel);
        }
        found.is_some()
    }

    /// Makes a channel report about a subchannel with a different device.
    ///
    /// - `subchannel`: the subchannel.
    fn report_device(&self, subchannel: &Subchannel) {
        // In S/370, there are no subchannels and no reports.
        if self.mode().has_subchannels() {
            self.shared.reports.add_device(subchannel.id());
            self.shared.call_listener();
        }
    }

    /// Returns true if there are channel reports that the program does not know about. This
    /// function is fast, so that a CPU can call it often.
    pub fn has_new_report(&self) -> bool {
        self.shared.reports.is_new()
    }

    /// Tells that the program gets an interruption for the new reports. The result is false if
    /// a different CPU was first.
    pub fn accept_report(&self) -> bool {
        self.shared.reports.accept()
    }

    /// Removes the next word of the channel reports.
    pub fn next_report(&self) -> Option<u32> {
        self.shared.reports.next()
    }

    /// Selects the measurement blocks. The channel subsystem counts the channel programs of
    /// each subchannel in its block, if the program enables this for the subchannel.
    ///
    /// - `blocks`: the absolute address of the first block and the access key. `None` stops the
    ///   measurement.
    pub fn set_measurement(&self, blocks: Option<(u64, u8)>) {
        self.shared.measurement.set(blocks);
    }

    /// Returns a subchannel.
    ///
    /// - `id`: the name of the subchannel.
    pub fn subchannel(&self, id: SubchannelId) -> Option<Arc<Subchannel>> {
        let directory = self.directory.read().unwrap_or_else(PoisonError::into_inner);
        directory.subchannels.get(&id).cloned()
    }

    /// Returns the subchannel of a device.
    ///
    /// - `set`: the subchannel set.
    /// - `device`: the device number.
    pub fn find_device(&self, set: u8, device: u16) -> Option<Arc<Subchannel>> {
        let directory = self.directory.read().unwrap_or_else(PoisonError::into_inner);
        let id = directory.devices.get(&(set, device))?;
        directory.subchannels.get(id).filter(|subchannel| subchannel.is_valid()).cloned()
    }

    /// Returns all subchannels, in the sequence of their names.
    pub fn subchannels(&self) -> Vec<Arc<Subchannel>> {
        let directory = self.directory.read().unwrap_or_else(PoisonError::into_inner);
        directory.subchannels.values().cloned().collect()
    }

    /// Returns one bit for each class that has an interruption. Class 0 is the first bit. This
    /// function is fast, so that a CPU can call it often.
    pub fn pending_classes(&self) -> u32 {
        self.shared.interruptions.classes()
    }

    /// Removes the first interruption of the permitted classes from the queue.
    ///
    /// - `mask`: one bit for each permitted class. Class 0 is the first bit.
    /// - `set`: the channel set of an S/370 CPU, or `None` for the interruptions of all
    ///   subchannel sets.
    pub fn accept_interruption(&self, mask: u32, set: Option<u8>) -> Option<Interruption> {
        loop {
            let id = self.shared.interruptions.take(mask, set)?;
            let subchannel = self.subchannel(id)?;
            // If a different CPU removed the status a moment ago, this function continues with
            // the next interruption.
            if let Some(Accepted { parameter, class, is_for_queues }) = subchannel.accept() {
                return Some(Interruption { subchannel, parameter, class, is_for_queues });
            }
        }
    }

    /// Returns the subchannels of the devices on an S/370 channel.
    ///
    /// - `set`: the channel set.
    /// - `channel`: the channel. It is the first byte of the device number.
    pub fn channel(&self, set: u8, channel: u8) -> Vec<Arc<Subchannel>> {
        let first = u16::from_be_bytes([channel, 0]);
        let directory = self.directory.read().unwrap_or_else(PoisonError::into_inner);
        directory
            .devices
            .range((set, first)..=(set, first | 0xFF))
            .filter_map(|(_, id)| directory.subchannels.get(id))
            .filter(|subchannel| subchannel.is_valid())
            .cloned()
            .collect()
    }

    /// Returns the channel paths that a channel program uses now, with one bit for each
    /// identifier. Identifier 0 is the first bit of the first byte.
    pub fn busy_paths(&self) -> [u8; 32] {
        let mut paths = [0; 32];
        for identifier in self.subchannels().iter().filter_map(|other| other.busy_path()) {
            paths[usize::from(identifier / 8)] |= 0x80 >> (identifier % 8);
        }
        paths
    }

    /// Returns the channel paths that exist, those that exist and are not available, and those
    /// that are available. Each part has one bit for each path. Path 0 is the first bit of the
    /// first byte.
    pub fn path_states(&self) -> [[u8; 32]; 3] {
        let [mut installed, mut standby, mut online] = [[0; 32]; 3];
        for subchannel in self.subchannels() {
            let (control, _) = subchannel.store();
            let available = control.installed_paths & control.available_paths;
            for (index, path) in (0..).zip(control.path_identifiers) {
                let bit = 0x80 >> index;
                let (byte, mask) = (usize::from(path / 8), 0x80 >> (path % 8));
                if control.installed_paths & bit != 0 {
                    installed[byte] |= mask;
                }
                if available & bit != 0 {
                    online[byte] |= mask;
                }
            }
        }
        for (byte, standby) in standby.iter_mut().enumerate() {
            *standby = installed[byte] & !online[byte];
        }
        [installed, standby, online]
    }

    /// Ends all functions, and sets all subchannels and the channel sets to their initial
    /// state.
    pub fn reset(&self) {
        self.sets.reset();
        self.shared.reports.clear();
        self.shared.measurement.set(None);
        for subchannel in self.subchannels() {
            subchannel.reset();
        }
    }

    /// Ends all functions that use a channel path. It returns false if no device uses it. A
    /// channel report also contains this result.
    ///
    /// - `identifier`: the identifier of the channel path.
    pub fn reset_path(&self, identifier: u8) -> bool {
        let mut is_used = false;
        for subchannel in self.subchannels() {
            if subchannel.uses_path(identifier) {
                subchannel.reset();
                is_used = true;
            }
        }
        self.shared.reports.add_path(identifier, is_used);
        self.shared.call_listener();
        is_used
    }
}

impl Drop for ChannelSubsystem {
    /// Ends all channel programs and removes the control units. Thus no host thread waits for a
    /// device, and all files of the devices are closed when this function returns.
    fn drop(&mut self) {
        self.reset();
        for subchannel in self.subchannels() {
            subchannel.set_unit(None);
        }
    }
}
