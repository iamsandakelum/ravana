//! Moments on the PC's local clock, as Windows' time zone settings give
//! them, such as when a save was written.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// Hundreds of nanoseconds from 1601, where Windows' clock starts, to 1970.
const FROM_1601: u64 = 116_444_736_000_000_000;

/// A moment on the PC's local clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Local {
    /// The year.
    pub year: u16,
    /// The month, 1 to 12.
    pub month: u16,
    /// The day of the month, 1 to 31.
    pub day: u16,
    /// The hour, 0 to 23.
    pub hour: u16,
    /// The minute.
    pub minute: u16,
    /// The second.
    pub second: u16,
}

/// `moment` on the PC's local clock; `None` before 1970 or when Windows
/// cannot convert it.
pub fn local(moment: SystemTime) -> Option<Local> {
    let since = moment.duration_since(UNIX_EPOCH).ok()?;
    let ticks = FROM_1601.checked_add(u64::try_from(since.as_nanos() / 100).ok()?)?;
    let file = FILETIME {
        dwLowDateTime: u32::try_from(ticks & 0xFFFF_FFFF).ok()?,
        dwHighDateTime: u32::try_from(ticks >> 32).ok()?,
    };
    let mut utc = SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&raw const file, &raw mut utc) }.ok()?;
    let mut here = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut here) }.ok()?;
    Some(Local {
        year: here.wYear,
        month: here.wMonth,
        day: here.wDay,
        hour: here.wHour,
        minute: here.wMinute,
        second: here.wSecond,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::local;

    /// A moment converts to a date within a day of the UTC one, whatever
    /// the PC's time zone.
    #[test]
    fn converts() {
        let moment = UNIX_EPOCH + Duration::from_secs(1_796_202_279);
        let here = local(moment).unwrap();
        assert_eq!((here.year, here.month), (2026, 12));
        assert!((1..=3).contains(&here.day), "{here:?}");
        assert!(local(UNIX_EPOCH - Duration::from_secs(1)).is_none());
    }
}
