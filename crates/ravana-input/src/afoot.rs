//! The keys on foot in a vehicle's seat, which F5 switches, unless
//! `RAVANA_FOOT_KEY=0`: a scene or a minigame a script plays while the
//! player sits may read the controls on foot, where the keys of the seat
//! pressed the throttle, the brake and the rest. F5 again gives the seat its
//! keys back, as does leaving the vehicle.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;

/// F5's virtual key.
const F5: usize = 0x74;

/// The bit of a key message's `lparam` set on a repeat.
const REPEAT: isize = 1 << 30;

/// Whether the keys on foot are asked for in a seat.
static FORCED: AtomicBool = AtomicBool::new(false);

/// Whether F5 switches the keys on foot in a seat, `RAVANA_FOOT_KEY`, on
/// unless 0.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_FOOT_KEY").is_none_or(|value| value != "0"))
}

/// Whether the keys on foot are asked for in a seat now.
pub(crate) fn forced() -> bool {
    FORCED.load(Ordering::Acquire)
}

/// The player left the vehicle: the seat's keys come back with the next
/// seat. Whether F5 had asked for the keys on foot.
pub(crate) fn left() -> bool {
    FORCED.swap(false, Ordering::AcqRel)
}

/// Handles a message of the game's window, on its thread: F5 going down
/// switches the keys on foot in a seat, and neither it nor its repeats go
/// further; the answer when the message is handled here.
pub(crate) fn window_message(message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    if message != WM_KEYDOWN || wparam != F5 || !wanted() {
        return None;
    }
    if lparam & REPEAT == 0 {
        let on = !FORCED.fetch_xor(true, Ordering::AcqRel);
        tracing::info!(target: "input", on, "F5: the keys on foot in a vehicle's seat (RAVANA_FOOT_KEY)");
    }
    Some(0)
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP};

    use super::{forced, left, window_message};

    /// F5 switches the keys on foot, its repeats and other keys do nothing,
    /// and leaving the seat ends it.
    #[test]
    fn f5_switches_the_keys_on_foot() {
        let _ = left();
        assert_eq!(window_message(WM_KEYDOWN, 0x74, 0), Some(0));
        assert!(forced());
        assert_eq!(window_message(WM_KEYDOWN, 0x74, 1 << 30), Some(0));
        assert!(forced());
        assert_eq!(window_message(WM_KEYUP, 0x74, 0), None);
        assert_eq!(window_message(WM_KEYDOWN, 0x75, 0), None);
        assert_eq!(window_message(WM_KEYDOWN, 0x74, 0), Some(0));
        assert!(!forced());
        assert_eq!(window_message(WM_KEYDOWN, 0x74, 0), Some(0));
        assert!(left());
        assert!(!forced());
    }
}
