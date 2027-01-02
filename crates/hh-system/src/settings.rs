// SPDX-License-Identifier: QPL-1.0

//! Gives the properties of a configuration to the machine.

use hh_machine::{Architecture, Machine};
use hh_processor::Clock;
use hh_processor::system::{Identity, Partition};
use hh_text::CodePage;
use jiff::civil::Date;
use jiff::{Timestamp, ToSpan, tz};
use std::time::Duration;

use crate::config::{ClockProperties, MachineConfig, MachineProperties, PartitionNumber};

/// The TCP port for the terminals, if the configuration has none.
const TERMINAL_PORT: u16 = 3270;
/// The number of seconds in one day.
const DAY: i64 = 86_400;
/// The year in which the clock usually starts from zero.
const USUAL_EPOCH: u16 = 1900;
/// The size of main storage, if the configuration has none.
const USUAL_STORAGE: u64 = 2 << 20;

/// Gives the changes of the properties to the machine.
///
/// - `machine`: the machine.
/// - `old`, `new`: the properties before and after the change.
pub(crate) fn configure(
    machine: &mut Machine,
    old: &MachineConfig,
    new: &MachineConfig,
) -> Result<(), String> {
    let (before, after) = (&old.machine, &new.machine);
    let text = |error: hh_machine::MachineError| error.to_string();
    let (cpus, max_cpus) = (after.cpus.unwrap_or(1), after.max_cpus);
    if max_cpus.is_some_and(|max| cpus > max) {
        return Err(format!("the machine cannot have more than {} CPUs", max_cpus.unwrap_or(0)));
    }
    let needs_stop = before.architecture != after.architecture
        || before.main_storage != after.main_storage
        || before.expanded_storage != after.expanded_storage
        || before.cpus != after.cpus;
    if needs_stop && has_operating_cpu(machine) {
        return Err("all CPUs must be stopped".to_owned());
    }
    if before.architecture != after.architecture {
        machine.set_architecture(after.architecture.unwrap_or_default()).map_err(text)?;
    }
    if before.main_storage != after.main_storage {
        let size = after.main_storage.map_or(USUAL_STORAGE, |size| size.0);
        let size = size.next_multiple_of(hh_storage::PAGE_SIZE);
        machine.set_storage_size(size).map_err(text)?;
    }
    if before.expanded_storage != after.expanded_storage {
        let size = after.expanded_storage.map_or(0, |size| size.0);
        machine.set_expanded_storage_size(size).map_err(text)?;
    }
    if before.cpus != after.cpus {
        machine.set_cpu_count(cpus.into()).map_err(text)?;
    }
    let service = &machine.system().service;
    service.set_page(code_page(new)?);
    service.set_load_parameter(after.load_parameter.as_deref().unwrap_or_default());
    machine.set_identity(identity(after, machine.architecture()));
    if old.clock != new.clock {
        machine.clock().set_difference(clock_difference(&new.clock)?);
    }
    Ok(())
}

/// Returns true if one or more CPUs are not in the stopped state.
///
/// - `machine`: the machine.
pub(crate) fn has_operating_cpu(machine: &Machine) -> bool {
    let signals = &machine.system().signals;
    signals.addresses().into_iter().any(|cpu| signals.is_operating(cpu) == Some(true))
}

/// Makes the data that identifies the machine to the guest.
///
/// - `properties`: the properties. A property without a value has the usual value of Hyperion.
/// - `architecture`: the architecture. S/370 has no logical partitions.
fn identity(properties: &MachineProperties, architecture: Architecture) -> Identity {
    let usual = Identity::default();
    let usual_partition = usual.partition.unwrap_or(Partition {
        number: 1,
        name: String::new(),
        has_long_number: false,
    });
    let (number, has_long_number) = match properties.partition {
        _ if architecture == Architecture::S370 => (None, false),
        Some(PartitionNumber::Basic) => (None, false),
        Some(PartitionNumber::Short(number)) => (Some(number.into()), false),
        Some(PartitionNumber::Long(number)) => (Some(number.into()), true),
        None => (Some(usual_partition.number), false),
    };
    let name = properties.partition_name.as_ref().map(|name| name.to_ascii_uppercase());
    let name = name.unwrap_or(usual_partition.name);
    let name_of = |property: Option<&String>, usual| property.cloned().unwrap_or(usual);
    Identity {
        serial: properties.serial.map_or(usual.serial, |serial| serial.0),
        machine_type: properties.model.map_or(usual.machine_type, |model| model.0 as u16),
        version: properties.version.map_or(usual.version, |version| version.0 as u8),
        always_has_version: properties.always_has_version.unwrap_or(false),
        manufacturer: name_of(
            properties.manufacturer.as_ref().map(|name| &name.0),
            usual.manufacturer,
        ),
        model: name_of(properties.model_name.as_ref().map(|name| &name.0), usual.model),
        plant: name_of(properties.plant.as_ref().map(|name| &name.0), usual.plant),
        partition: number.map(|number| Partition { number, name, has_long_number }),
    }
}

/// Returns the difference between the clock of the guest and that of the host, in TOD units.
///
/// - `properties`: the properties of the clock.
fn clock_difference(properties: &ClockProperties) -> Result<i64, String> {
    let today = Timestamp::now().to_zoned_datetime(tz::TimeZone::UTC).date();
    let year = |year| Date::new(year, 1, 1).map_err(|error| error.to_string());
    // The guest has the same month and the same day, but a different year.
    let years = i64::from(properties.year_offset.unwrap_or(0));
    let other = today.checked_add(years.years()).map_err(|error| error.to_string())?;
    let epoch = year(properties.epoch.unwrap_or(USUAL_EPOCH) as i16)?;
    let days = days_between(today, other) - days_between(year(USUAL_EPOCH as i16)?, epoch);
    let minutes = properties.time_zone.map_or(0, |zone| i64::from(zone.0));
    let seconds = days * DAY + minutes * 60;
    let units = Clock::units(Duration::from_secs(seconds.unsigned_abs())) as i64;
    Ok(units.wrapping_mul(seconds.signum()))
}

/// Returns the number of days from one date to a different one.
///
/// - `first`, `second`: the dates.
fn days_between(first: Date, second: Date) -> i64 {
    first.duration_until(second).as_secs() / DAY
}

/// Returns the code page of a configuration.
///
/// - `config`: the configuration.
pub(crate) fn code_page(config: &MachineConfig) -> Result<&'static CodePage, String> {
    config.machine.code_page.as_deref().map_or(Ok(Default::default()), |name| {
        CodePage::find(name).ok_or_else(|| format!("the code page {name:?} does not exist"))
    })
}

/// Returns the address at which the terminals connect.
///
/// - `config`: the configuration.
pub(crate) fn terminal_address(config: &MachineConfig) -> String {
    server_address(config.console.address.as_ref(), config.console.port.unwrap_or(TERMINAL_PORT))
}

/// Returns the address at which other emulators can use the disks, if this is permitted.
///
/// - `config`: the configuration.
pub(crate) fn sharing_address(config: &MachineConfig) -> Option<String> {
    let port = config.sharing.port.filter(|port| *port != 0)?;
    Some(server_address(config.sharing.address.as_ref(), port))
}

/// Returns the address of a server.
///
/// - `address`: the address of the host, or `None` for all addresses.
/// - `port`: the TCP port.
fn server_address(address: Option<&String>, port: u16) -> String {
    address.map_or_else(|| port.to_string(), |address| format!("{address}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TimeZone;

    #[test]
    fn the_clock_can_have_a_different_year_and_time_zone() {
        let units = |seconds: i64| seconds * 4_096_000_000;
        let difference = |epoch, year_offset, minutes| {
            let time_zone = Some(TimeZone(minutes));
            let clock = ClockProperties { epoch: Some(epoch), year_offset, time_zone };
            clock_difference(&clock).unwrap()
        };
        assert_eq!(difference(1900, None, -60), units(-3600));
        // There are 14 leap years from 1900 to 1959, because 1900 has no February 29.
        assert_eq!(difference(1960, None, 0), units(-DAY * (60 * 365 + 14)));
        // A period of 28 years has 7 leap days.
        let days = difference(1900, Some(-28), 0) / units(DAY);
        assert!((-10228..=-10227).contains(&days), "{days}");
    }
}
