//! Power source: mains or battery.

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Where the machine draws power from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    /// Mains power (the adapter is plugged in).
    Mains,
    /// The battery.
    Battery,
    /// Windows does not know.
    Unknown,
}

/// The current power source.
pub fn source() -> PowerSource {
    let mut status = SYSTEM_POWER_STATUS::default();
    match unsafe { GetSystemPowerStatus(&raw mut status) } {
        Ok(()) => match status.ACLineStatus {
            0 => PowerSource::Battery,
            1 => PowerSource::Mains,
            _ => PowerSource::Unknown,
        },
        Err(_) => PowerSource::Unknown,
    }
}
