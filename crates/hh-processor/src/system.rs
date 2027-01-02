// SPDX-License-Identifier: QPL-1.0
// HSCEMODE.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2009
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2011-2024
// LOADPARM.C   (C) Copyright Jan Jaeger, 2004-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2013-2021
// Translated to Rust from hscemode.c and loadparm.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The data that all CPUs of a machine share: the names and numbers that identify the
//! machine to the guest, the topology, and the signals.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread;

use hh_channel::{ChannelMode, ChannelSubsystem};
use hh_crypto::{IDENTIFICATION, WrappingKeys};
use hh_service::ServiceProcessor;
use hh_storage::{ExpandedStorage, MainStorage};

use crate::code_page;
use crate::signals::SignalGroup;

/// The largest number of CPUs in a machine.
pub const MAX_CPUS: u16 = 128;

/// Returns the speed of each CPU, in percent of the speed of one CPU without others. The first
/// element is for a machine with two CPUs.
pub fn speed_factors() -> Vec<u16> {
    /// Each CPU decreases the speed of all CPUs to this percentage.
    const SHARED_PERCENT: u32 = 95;
    // After this number of CPUs, a CPU does not decrease the speed.
    let host_cpus = thread::available_parallelism().map_or(1, usize::from);
    let mut factor = 100 << 8;
    (0..usize::from(MAX_CPUS - 1))
        .map(|index| {
            if index < host_cpus {
                factor = factor * SHARED_PERCENT / 100;
            }
            ((factor + 128) >> 8).max(1) as u16
        })
        .collect()
}

/// The logical partition in which the guest operates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// The number of the partition.
    pub number: u16,
    /// The name of the partition: a maximum of 8 characters.
    pub name: String,
    /// The identification of a CPU contains eight bits of the partition number, and no CPU
    /// address. Otherwise, it contains four bits of each.
    pub has_long_number: bool,
}

/// The data that identifies a machine to the guest.
///
/// The default values are those that Hyperion uses if the configuration has none. Some guest
/// programs examine them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The serial number: 24 bits.
    pub serial: u32,
    /// The machine type, for example `0x3090`.
    pub machine_type: u16,
    /// The version code.
    pub version: u8,
    /// A z/Architecture CPU also shows the version code. Usually it shows zero.
    pub always_has_version: bool,
    /// The manufacturer: a maximum of 16 characters.
    pub manufacturer: String,
    /// The model: a maximum of 16 characters.
    pub model: String,
    /// The plant of manufacture: a maximum of 4 characters.
    pub plant: String,
    /// The logical partition, or `None` if the guest uses the full machine.
    pub partition: Option<Partition>,
}

impl Default for Identity {
    fn default() -> Self {
        Self {
            serial: 1,
            machine_type: 0x0586,
            version: 0xFD,
            always_has_version: false,
            manufacturer: "HRC".to_owned(),
            model: "EMULATOR".to_owned(),
            plant: "ZZ".to_owned(),
            partition: Some(Partition {
                number: 1,
                name: "HERCULES".to_owned(),
                has_long_number: false,
            }),
        }
    }
}

/// The form of the identification of a CPU. It is different in each architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityFormat {
    /// The S/370 form: the full serial number.
    Serial,
    /// The ESA/390 form: the CPU address and the partition replace a part of the number.
    Address,
    /// The z/Architecture form: as ESA/390, but usually with no version code.
    NoVersion,
}

impl Identity {
    /// Returns the identification that `STIDP` stores.
    ///
    /// - `address`: the address of the CPU.
    /// - `format`: the form for the architecture of the CPU.
    pub fn cpu_id(&self, address: u16, format: IdentityFormat) -> u64 {
        let address = u32::from(address.min(15)) << 20;
        let (serial, has_long_number) = match &self.partition {
            _ if format == IdentityFormat::Serial => (self.serial & 0xFF_FFFF, false),
            None => (self.serial & 0x0F_FFFF | address, false),
            Some(Partition { number, has_long_number: true, .. }) => {
                (self.serial & 0xFFFF | u32::from(*number.min(&255)) << 16, true)
            }
            Some(Partition { number, .. }) => {
                (self.serial & 0xFFFF | u32::from(number & 15) << 16 | address, false)
            }
        };
        let has_version = self.always_has_version || format != IdentityFormat::NoVersion;
        u64::from(if has_version { self.version } else { 0 }) << 56
            | u64::from(serial) << 32
            | u64::from(self.machine_type) << 16
            | u64::from(has_long_number) << 15
    }

    /// Makes random keys to protect the keys of the guest. Their verification patterns start
    /// with the identification, and the name and the low byte of the number of the partition.
    fn make_wrapping_keys(&self) -> WrappingKeys {
        let (number, name) = self
            .partition
            .as_ref()
            .map_or((0, ""), |partition| (partition.number, &partition.name));
        let mut identification = [0; IDENTIFICATION];
        identification[..8]
            .copy_from_slice(&self.cpu_id(0, IdentityFormat::NoVersion).to_be_bytes());
        identification[8..16].copy_from_slice(&code_page::to_guest(&format!("{name:<8.8}")));
        identification[16] = number as u8;
        WrappingKeys::new(&identification)
    }
}

/// The topology of the CPUs. The guest can request that the machine gives more host time to
/// some of its CPUs (vertical polarization). This machine records the request, but all CPUs
/// continue to get the same time.
#[derive(Debug, Default)]
pub struct Topology {
    is_vertical: AtomicBool,
    has_change: AtomicBool,
}

impl Topology {
    /// Returns true if the polarization is vertical.
    pub fn is_vertical(&self) -> bool {
        self.is_vertical.load(Ordering::Acquire)
    }

    /// Changes the polarization. It returns false if the polarization does not change.
    ///
    /// - `is_vertical`: the new polarization.
    pub fn polarize(&self, is_vertical: bool) -> bool {
        let is_different = self.is_vertical.swap(is_vertical, Ordering::AcqRel) != is_vertical;
        if is_different {
            self.has_change.store(true, Ordering::Release);
        }
        is_different
    }

    /// Returns true one time after one or more changes.
    pub fn take_change(&self) -> bool {
        self.has_change.swap(false, Ordering::AcqRel)
    }
}

/// The device of an initial program load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadDevice {
    /// The subchannel set.
    pub set: u8,
    /// The device number.
    pub number: u16,
}

/// The data that all CPUs of a machine share.
#[derive(Debug)]
pub struct System {
    /// Connects the CPUs.
    pub signals: Arc<SignalGroup>,
    /// The topology of the CPUs.
    pub topology: Topology,
    /// Runs the channel programs. It wakes all CPUs when there is a new interruption.
    pub channels: ChannelSubsystem,
    /// Connects the operating system to the operator.
    pub service: ServiceProcessor,
    /// The operator pressed the interrupt key, and no CPU accepted the interruption.
    interrupt_key: AtomicBool,
    load_device: Mutex<Option<LoadDevice>>,
    identity: RwLock<Arc<Identity>>,
    wrapping_keys: RwLock<Arc<WrappingKeys>>,
    expanded_storage: RwLock<Option<Arc<ExpandedStorage>>>,
}

impl System {
    /// Makes the data for a machine with the default identity and no devices.
    ///
    /// - `storage`: the main storage of the machine.
    /// - `mode`: the type of the channels.
    pub fn new(storage: Arc<MainStorage>, mode: ChannelMode) -> Self {
        let identity = Identity::default();
        let signals = Arc::<SignalGroup>::default();
        let channels = ChannelSubsystem::new(storage, mode);
        let listener = Arc::clone(&signals);
        channels.on_interruption(move || listener.wake_all());
        let listener = Arc::clone(&signals);
        let service = ServiceProcessor::new(move || listener.wake_all());
        Self {
            signals,
            channels,
            service,
            topology: Topology::default(),
            interrupt_key: AtomicBool::new(false),
            load_device: Mutex::default(),
            wrapping_keys: RwLock::new(Arc::new(identity.make_wrapping_keys())),
            identity: RwLock::new(Arc::new(identity)),
            expanded_storage: RwLock::default(),
        }
    }

    /// Makes an external interruption pending. The first CPU that permits it accepts it. This
    /// is the function of the interrupt key of the operator.
    pub fn press_interrupt_key(&self) {
        self.interrupt_key.store(true, Ordering::Release);
        self.signals.wake_all();
    }

    /// Returns true if an interruption from the interrupt key is pending.
    #[inline]
    pub fn has_interrupt_key(&self) -> bool {
        self.interrupt_key.load(Ordering::Acquire)
    }

    /// Removes the pending interruption from the interrupt key. It returns false if there was
    /// none, for example because a different CPU accepted it.
    pub fn take_interrupt_key(&self) -> bool {
        self.interrupt_key.swap(false, Ordering::AcqRel)
    }

    /// Returns the device of the last initial program load, or the one that the guest selected
    /// for the next. It is `None` if the program came from files of the host.
    pub fn load_device(&self) -> Option<LoadDevice> {
        *self.load_device.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the device of [`System::load_device`].
    ///
    /// - `device`: the device.
    pub fn set_load_device(&self, device: Option<LoadDevice>) {
        *self.load_device.lock().unwrap_or_else(PoisonError::into_inner) = device;
    }

    /// Returns the data that identifies the machine.
    pub fn identity(&self) -> Arc<Identity> {
        Arc::clone(&self.identity.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Changes the data that identifies the machine.
    ///
    /// - `identity`: the new data.
    pub fn set_identity(&self, identity: Identity) {
        *self.identity.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(identity);
    }

    /// Returns expanded storage, or `None` if the machine has none.
    pub fn expanded_storage(&self) -> Option<Arc<ExpandedStorage>> {
        self.expanded_storage.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Replaces expanded storage.
    ///
    /// - `storage`: the new expanded storage, or `None` to remove it.
    pub fn set_expanded_storage(&self, storage: Option<Arc<ExpandedStorage>>) {
        *self.expanded_storage.write().unwrap_or_else(PoisonError::into_inner) = storage;
    }

    /// Returns the keys that protect the keys of the guest.
    pub fn wrapping_keys(&self) -> Arc<WrappingKeys> {
        Arc::clone(&self.wrapping_keys.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Makes new keys to protect the keys of the guest. Each clear reset does this.
    pub fn renew_wrapping_keys(&self) {
        let keys = self.identity().make_wrapping_keys();
        *self.wrapping_keys.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes an identity with the numbers of the Hyperion test script `stidp`.
    fn identity(partition: Option<(u16, bool)>) -> Identity {
        let partition = partition.map(|(number, has_long_number)| Partition {
            number,
            name: String::new(),
            has_long_number,
        });
        let (serial, machine_type, version) = (0x66_6666, 0x4444, 0xAA);
        Identity { serial, machine_type, version, partition, ..Identity::default() }
    }

    #[test]
    fn the_cpu_identification_has_a_form_for_each_architecture() {
        use IdentityFormat::{Address, NoVersion, Serial};
        for (partition, address, format, id) in [
            (None, 1, Serial, 0xAA66_6666_4444_0000),
            (Some((9, true)), 1, Serial, 0xAA66_6666_4444_0000),
            (None, 1, Address, 0xAA16_6666_4444_0000),
            (Some((9, false)), 0, Address, 0xAA09_6666_4444_0000),
            (Some((0x11, false)), 20, NoVersion, 0x00F1_6666_4444_0000),
            (Some((0x1234, true)), 1, NoVersion, 0x00FF_6666_4444_8000),
        ] {
            assert_eq!(identity(partition).cpu_id(address, format), id, "{partition:?} {format:?}");
        }
        let identity = Identity { always_has_version: true, ..identity(None) };
        assert_eq!(identity.cpu_id(0, NoVersion), 0xAA06_6666_4444_0000);
    }

    #[test]
    fn the_topology_reports_a_change_one_time() {
        let topology = Topology::default();
        assert!(!topology.polarize(false));
        assert!(!topology.take_change());
        assert!(topology.polarize(true));
        assert!(!topology.polarize(true));
        assert!(topology.is_vertical());
        assert!(topology.take_change());
        assert!(!topology.take_change());
    }
}
