// SPDX-License-Identifier: QPL-1.0

//! The times of the host for the labels of a disk or a tape.

use std::time::SystemTime;

use hh_volume::Date;
use hh_volume::cms::CmsTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// Returns the day of today in the time zone of the host.
pub fn today() -> Date {
    let today = ZonedDateTime::now();
    Date { year: today.year() as u16, day: today.day_of_year() as u16 }
}

/// Converts a time to the time zone of the host. The value of a time before the year 1900 is zero.
///
/// - `time`: the time.
pub fn cms_time(time: SystemTime) -> CmsTime {
    let Ok(time) = Timestamp::try_from(time) else { return CmsTime::default() };
    let time = time.to_zoned_datetime(TimeZone::system());
    let Some(year) = u16::try_from(time.year()).ok().filter(|year| *year >= 1900) else {
        return CmsTime::default();
    };
    let [month, day, hour, minute, second] =
        [time.month(), time.day(), time.hour(), time.minute(), time.second()]
            .map(|value| value as u8);
    CmsTime { year, month, day, hour, minute, second }
}
