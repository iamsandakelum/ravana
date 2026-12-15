//! Keys and mouse buttons held that Windows says are up. A release Raw
//! Input never reports, or one the reading loses, would leave a key held
//! for good: a direction held so cancels the opposite one, a button held
//! keeps aiming or firing, and the key does nothing until it is pressed
//! and let go again. While the game's window is in front, a key or button
//! the input thread holds that Windows has said is up for a while is let
//! go; the mouse's buttons while `RAVANA_LOST_BUTTONS` is on.

use crate::context::Micros;
use crate::key::{self, KEYS, Key};

/// The virtual keys of the mouse's buttons 1 to 5 as Windows numbers them,
/// before any swap of the first two.
pub(crate) const BUTTON_KEYS: [u32; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];

/// The virtual key Windows tells the state of the mouse's button `number`
/// by, its first two buttons swapped when `swapped`.
pub(crate) fn button_key(number: u8, swapped: bool) -> Option<u32> {
    let physical = match (swapped, number) {
        (true, 1) => 2,
        (true, 2) => 1,
        (_, number) => number,
    };
    BUTTON_KEYS
        .get(usize::from(physical).checked_sub(1)?)
        .copied()
}

/// Whether Windows says `key` is up, `down` saying whether it says a
/// virtual key is down: a mouse button, when `buttons`, by its button's
/// virtual key, the first two swapped when `swapped`; a key of the keyboard
/// by `virtual_key`, the virtual key of a scan code and whether it is
/// extended, 0 for none, a key of the numeric keypad only when both its
/// number and the key it is with Num Lock off are up. Never a key with no
/// virtual key, nor Pause or the wheel.
pub(crate) fn says_up(
    key: Key,
    (swapped, buttons): (bool, bool),
    down: impl Fn(u32) -> bool,
    virtual_key: impl Fn(u8, bool) -> u32,
) -> bool {
    if let Some(number) = key.mouse_number() {
        return buttons && button_key(number, swapped).is_some_and(|button| !down(button));
    }
    let Some((code, extended)) = key.scan_code() else {
        return false;
    };
    let pressed = virtual_key(code, extended);
    pressed != 0
        && !down(pressed)
        && key::keypad_number(code, extended).is_none_or(|number| !down(number))
}

/// How long Windows must say a held key is up before it is let go: longer
/// than a release takes to reach the input thread.
pub(crate) const UP_FOR: Micros = 60_000;

/// Since when Windows has said each key held is up.
#[derive(Debug, Clone)]
pub(crate) struct Lost {
    /// For each key, since when Windows has said it is up while held.
    since: Vec<Option<Micros>>,
}

impl Lost {
    /// No key seen up yet.
    pub(crate) fn new() -> Self {
        Self {
            since: vec![None; KEYS],
        }
    }

    /// The keys among those `held` to let go at `now`, `up` saying whether
    /// Windows says a key is up: those it has said so of since at least
    /// [`UP_FOR`] before.
    pub(crate) fn released(
        &mut self,
        held: &[bool],
        up: impl Fn(Key) -> bool,
        now: Micros,
    ) -> Vec<Key> {
        let mut released = Vec::new();
        for (index, (&held, since)) in held.iter().zip(&mut self.since).enumerate() {
            match Key::from_index(index) {
                Some(key) if held && up(key) => {
                    let first = *since.get_or_insert(now);
                    if now.saturating_sub(first) >= UP_FOR {
                        released.push(key);
                        *since = None;
                    }
                }
                _ => *since = None,
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::{Lost, UP_FOR, button_key, says_up};
    use crate::key::{KEYS, Key};

    /// A mouse button counts as up when Windows says its button is up, the
    /// first two by each other's keys while swapped, and never while the
    /// buttons are left out, as they were; a keyboard key by its virtual
    /// key; the wheel never.
    #[test]
    fn mouse_buttons_count_as_up_too() {
        let only_primary_up = |virtual_key: u32| virtual_key != 0x01;
        let letter = |_: u8, _: bool| 0x44;
        let up = |name: &str, swapped: bool, buttons: bool| {
            says_up(
                Key::named(name).unwrap(),
                (swapped, buttons),
                only_primary_up,
                letter,
            )
        };
        assert!(up("Mouse1", false, true));
        assert!(!up("Mouse1", false, false), "buttons left out");
        assert!(
            !up("Mouse1", true, true),
            "swapped: its key is the second's"
        );
        assert!(up("Mouse2", true, true));
        assert!(!up("Mouse4", false, true));
        assert!(!up("D", false, true));
        assert!(says_up(
            Key::named("D").unwrap(),
            (false, true),
            |_| false,
            letter
        ));
        assert!(!says_up(Key::WHEEL_UP, (false, true), |_| false, letter));
        assert_eq!(button_key(3, true), Some(0x04));
        assert_eq!(button_key(5, false), Some(0x06));
        assert_eq!(button_key(6, false), None);
    }

    /// The key named `name`.
    fn key(name: &str) -> Key {
        Key::named(name).unwrap()
    }

    /// A key held that Windows says is up is let go once it has said so
    /// for a while, and only once; one Windows says is down, or that is
    /// not held, never; a key up only for a moment, as a release on its
    /// way, stays held.
    #[test]
    fn lets_go_of_keys_windows_says_are_up() {
        let mut lost = Lost::new();
        let mut held = vec![false; KEYS];
        held[key("D").index()] = true;
        held[key("A").index()] = true;
        let up = |key: Key| key == Key::named("D").unwrap();
        assert_eq!(lost.released(&held, up, 1_000), []);
        assert_eq!(lost.released(&held, up, 1_000 + UP_FOR / 2), []);
        assert_eq!(lost.released(&held, up, 1_000 + UP_FOR), [key("D")]);
        held[key("D").index()] = false;
        assert_eq!(lost.released(&held, up, 1_000 + 3 * UP_FOR), []);
        held[key("D").index()] = true;
        assert_eq!(lost.released(&held, up, 10_000_000), []);
        let never_up = |_: Key| false;
        assert_eq!(lost.released(&held, never_up, 10_000_000 + UP_FOR), []);
        assert_eq!(lost.released(&held, up, 20_000_000), []);
    }
}
