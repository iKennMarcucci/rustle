#![allow(unsafe_code)]

use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustle_jobs::{Civil, LocalTime, civil_utc};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows_sys::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx,
};

const TICKS_PER_SECOND: i64 = 10_000_000;
const NANOS_PER_TICK: u64 = 100;
const SECONDS_FROM_1601: i64 = 11_644_473_600;
const EMPTY: SYSTEMTIME = SYSTEMTIME {
    wYear: 0,
    wMonth: 0,
    wDayOfWeek: 0,
    wDay: 0,
    wHour: 0,
    wMinute: 0,
    wSecond: 0,
    wMilliseconds: 0,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct LocalClock;

impl LocalTime for LocalClock {
    /// Converts a moment to the wall-clock time of the PC's current time zone.
    ///
    /// # Arguments
    /// * `unix` - Seconds since the Unix epoch.
    ///
    /// # Returns
    /// The local date and time, following the zone's rules for that year.
    fn civil(&self, unix: i64) -> Civil {
        civil_in(ptr::null(), unix).unwrap_or_else(|| civil_utc(unix))
    }
}

/// Tells when Windows created this process.
///
/// # Returns
/// The moment, or `None` when Windows cannot tell.
pub fn process_started() -> Option<SystemTime> {
    let empty = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut ended, mut kernel, mut user) = (empty, empty, empty, empty);
    let read = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    let ticks = u64::from(created.dwHighDateTime) << u32::BITS | u64::from(created.dwLowDateTime);
    let since_1970 =
        ticks.checked_sub(u64::try_from(SECONDS_FROM_1601 * TICKS_PER_SECOND).ok()?)?;
    (read != 0).then(|| UNIX_EPOCH + Duration::from_nanos(since_1970 * NANOS_PER_TICK))
}

/// Converts a moment to the wall-clock time of a zone.
///
/// # Arguments
/// * `zone` - The zone, or null for the current one.
/// * `unix` - Seconds since the Unix epoch.
///
/// # Returns
/// The local date and time, or `None` for a moment Windows cannot represent.
fn civil_in(zone: *const DYNAMIC_TIME_ZONE_INFORMATION, unix: i64) -> Option<Civil> {
    let ticks = unix
        .checked_add(SECONDS_FROM_1601)?
        .checked_mul(TICKS_PER_SECOND)?;
    let ticks = u64::try_from(ticks).ok()?;
    let moment = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (EMPTY, EMPTY);
    let converted = unsafe {
        FileTimeToSystemTime(&moment, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTimeEx(zone, &utc, &mut local) != 0
    };
    if !converted {
        return None;
    }
    Some(Civil {
        year: i32::from(local.wYear),
        month: u8::try_from(local.wMonth).ok()?,
        day: u8::try_from(local.wDay).ok()?,
        hour: u8::try_from(local.wHour).ok()?,
        minute: u8::try_from(local.wMinute).ok()?,
        weekday: u8::try_from(local.wDayOfWeek).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use windows_sys::Win32::System::Time::EnumDynamicTimeZoneInformation;

    use crate::text::from_wide;

    const MOMENTS: [i64; 6] = [
        0,
        1_142_000_000,
        1_772_953_200,
        1_781_000_000,
        1_793_512_800,
        1_798_000_000,
    ];

    fn zone(name: &str) -> DYNAMIC_TIME_ZONE_INFORMATION {
        let mut zone = unsafe { std::mem::zeroed::<DYNAMIC_TIME_ZONE_INFORMATION>() };
        for index in 0.. {
            assert_eq!(
                unsafe { EnumDynamicTimeZoneInformation(index, &mut zone) },
                0,
                "{name} was not found"
            );
            if unsafe { from_wide(zone.TimeZoneKeyName.as_ptr()) } == name {
                break;
            }
        }
        zone
    }

    fn shown(local: Civil) -> String {
        format!(
            "{} {:02} {:02} {:02} {:02} {}",
            local.year, local.month, local.day, local.hour, local.minute, local.weekday
        )
    }

    fn dotnet(zone: &str) -> Vec<String> {
        let list = MOMENTS.map(|moment| moment.to_string()).join(",");
        let script = format!(
            "$zone = {zone}; $start = [DateTimeOffset]::FromUnixTimeSeconds(0); foreach ($s in {list}) {{ $t = [TimeZoneInfo]::ConvertTime($start.AddSeconds($s), $zone); $t.ToString('yyyy MM dd HH mm ') + [int]$t.DayOfWeek }}"
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .unwrap();
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| line.trim().to_string())
            .collect()
    }

    #[test]
    fn local_time_matches_what_dotnet_says() {
        let ours: Vec<String> = MOMENTS
            .iter()
            .map(|moment| shown(LocalClock.civil(*moment)))
            .collect();
        assert_eq!(ours, dotnet("[TimeZoneInfo]::Local"));
    }

    #[test]
    fn zones_follow_the_rules_of_each_year() {
        for name in ["Eastern Standard Time", "SA Pacific Standard Time"] {
            let zone = zone(name);
            let ours: Vec<String> = MOMENTS
                .iter()
                .map(|moment| shown(civil_in(&zone, *moment).unwrap()))
                .collect();
            let expected = dotnet(&format!("[TimeZoneInfo]::FindSystemTimeZoneById('{name}')"));
            assert_eq!(ours, expected, "{name}");
        }
        let eastern = zone("Eastern Standard Time");
        for (moment, expected) in [
            (1_143_000_000, "2006 03 21 23 00 2"),
            (1_174_536_000, "2007 03 22 00 00 4"),
        ] {
            assert_eq!(shown(civil_in(&eastern, moment).unwrap()), expected);
        }
    }

    #[test]
    fn moments_out_of_range_fall_back_to_utc() {
        assert_eq!(civil_in(ptr::null(), i64::MAX), None);
        assert_eq!(civil_in(ptr::null(), -SECONDS_FROM_1601 - 1), None);
    }

    #[test]
    fn this_process_started_a_moment_ago() {
        let age = process_started().unwrap().elapsed().unwrap();
        assert!(age < Duration::from_secs(600), "{age:?}");
    }
}
