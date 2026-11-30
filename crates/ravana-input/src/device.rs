//! Which device the player used last, for prompts: a controller or the
//! keyboard and mouse. Only deliberate use counts: a key going down, not
//! repeating; a stick or trigger pushed past a mark and let back before
//! it counts again; the mouse moved steadily, not bumped, and not just
//! after the controller was used. Both devices always drive the game.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use crate::context::Micros;
use crate::key::Key;
use crate::pad::Pad;

/// A device prompts can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    /// A controller.
    Controller,
    /// The keyboard and mouse.
    Keyboard,
}

/// How far a stick is pushed to count, and how far back to count again.
const STICK: (f32, f32) = (0.5, 0.3);

/// How far a trigger is pulled to count, and how far back to count again.
const TRIGGER: (f32, f32) = (0.25, 0.1);

/// Counts of motion within [`MOTION_WINDOW`] that count as use.
const MOTION_COUNTS: i64 = 24;

/// The span motion is summed over.
const MOTION_WINDOW: Micros = 100_000;

/// Reads in a row that must each move for motion to count.
const MOTION_STEPS: u8 = 3;

/// How long after the controller is used motion does not count.
const MOTION_QUIET: Micros = 1_000_000;

/// The device in use and its changes.
#[derive(Debug, Clone)]
pub struct Tracker {
    /// The device in use.
    current: Device,
    /// The device `RAVANA_PROMPTS` pins, if any.
    pinned: Option<Device>,
    /// Changes so far.
    generation: u64,
    /// Whether each stick and trigger may count again: left stick, right
    /// stick, left trigger, right trigger.
    armed: [bool; 4],
    /// The buttons held last.
    buttons: u32,
    /// When the controller was last used.
    controller_at: Option<Micros>,
    /// Recent motion: when, and how much.
    motion: Vec<(Micros, i64)>,
    /// Reads in a row with motion.
    moving: u8,
}

impl Tracker {
    /// A tracker starting at `start`, or pinned to `pinned`.
    #[must_use]
    pub fn new(start: Device, pinned: Option<Device>) -> Self {
        Self {
            current: pinned.unwrap_or(start),
            pinned,
            generation: 0,
            armed: [true; 4],
            buttons: 0,
            controller_at: None,
            motion: Vec::with_capacity(32),
            moving: 0,
        }
    }

    /// The device in use.
    #[must_use]
    pub const fn current(&self) -> Device {
        self.current
    }

    /// Changes so far.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Makes `device` the one in use; true when that changed it.
    fn using(&mut self, device: Device) -> bool {
        if self.pinned.is_some() || device == self.current {
            return false;
        }
        self.current = device;
        self.generation += 1;
        publish(device, self.generation);
        true
    }

    /// The controllers read `pad` at `now`; true when the device changed.
    pub fn controller(&mut self, pad: &Pad, now: Micros) -> bool {
        let pressed = pad.buttons & !self.buttons != 0;
        self.buttons = pad.buttons;
        let levels = [
            (pad.left_x.hypot(pad.left_y), STICK),
            (pad.right_x.hypot(pad.right_y), STICK),
            (pad.left_trigger, TRIGGER),
            (pad.right_trigger, TRIGGER),
        ];
        let mut pushed = false;
        for (armed, (level, (mark, back))) in self.armed.iter_mut().zip(levels) {
            if *armed && level >= mark {
                *armed = false;
                pushed = true;
            } else if !*armed && level < back {
                *armed = true;
            }
        }
        if pressed || pushed {
            self.controller_at = Some(now);
            return self.using(Device::Controller);
        }
        false
    }

    /// `key` went down, not repeating; true when the device changed.
    /// Ravana's own keys do not count.
    pub fn key_down(&mut self, key: Key) -> bool {
        if key.is_reserved() || key.name() == "?" {
            return false;
        }
        self.using(Device::Keyboard)
    }

    /// The mouse moved `(dx, dy)` in the read at `now`; true when the
    /// device changed.
    pub fn motion(&mut self, (dx, dy): (i32, i32), now: Micros) -> bool {
        let amount = i64::from(dx).abs() + i64::from(dy).abs();
        self.moving = if amount > 0 {
            self.moving.saturating_add(1)
        } else {
            0
        };
        self.motion
            .retain(|(at, _)| now.saturating_sub(*at) < MOTION_WINDOW);
        if amount > 0 {
            self.motion.push((now, amount));
        }
        let quiet = self
            .controller_at
            .is_some_and(|at| now.saturating_sub(at) < MOTION_QUIET);
        let total: i64 = self.motion.iter().map(|(_, amount)| amount).sum();
        if !quiet && self.moving >= MOTION_STEPS && total >= MOTION_COUNTS {
            return self.using(Device::Keyboard);
        }
        false
    }
}

/// The device in use, as published: 0 a controller, 1 the keyboard.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The count of changes of the device, as published.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Whether a device has been published yet.
static KNOWN: AtomicBool = AtomicBool::new(false);

/// Publishes `device`, the `generation`th change.
pub fn publish(device: Device, generation: u64) {
    CURRENT.store(u8::from(device == Device::Keyboard), Ordering::Release);
    GENERATION.store(generation, Ordering::Release);
    KNOWN.store(true, Ordering::Release);
}

/// Whether the device in use is known yet: input has been read once.
#[must_use]
pub fn known() -> bool {
    KNOWN.load(Ordering::Acquire)
}

/// The device in use.
#[must_use]
pub fn current() -> Device {
    if CURRENT.load(Ordering::Acquire) == 1 {
        Device::Keyboard
    } else {
        Device::Controller
    }
}

/// The count of changes of the device.
#[must_use]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::{Device, Tracker};
    use crate::key::Key;
    use crate::pad::{self, Pad};

    /// A key switches to the keyboard, a button back to the controller;
    /// Ravana's keys do not count.
    #[test]
    fn keys_and_buttons_switch() {
        let mut tracker = Tracker::new(Device::Controller, None);
        assert!(!tracker.key_down(Key::named("F9").unwrap()));
        assert!(tracker.key_down(Key::named("W").unwrap()));
        assert_eq!(tracker.current(), Device::Keyboard);
        let press = Pad {
            buttons: pad::A,
            ..Pad::default()
        };
        assert!(tracker.controller(&press, 0));
        assert!(!tracker.controller(&press, 4_000));
        assert_eq!(tracker.generation(), 2);
    }

    /// A stick resting near its mark counts once until it goes back past
    /// the lower mark.
    #[test]
    fn sticks_do_not_flap() {
        let mut tracker = Tracker::new(Device::Keyboard, None);
        let stick = |x| Pad {
            left_x: x,
            ..Pad::default()
        };
        assert!(tracker.controller(&stick(0.55), 0));
        tracker.key_down(Key::named("W").unwrap());
        assert!(!tracker.controller(&stick(0.45), 1));
        assert!(!tracker.controller(&stick(0.55), 2));
        assert!(!tracker.controller(&stick(0.2), 3));
        assert!(tracker.controller(&stick(0.6), 4));
    }

    /// A bump of the mouse does not count, steady motion does, and not
    /// just after the controller was used.
    #[test]
    fn motion_must_be_steady() {
        let mut tracker = Tracker::new(Device::Controller, None);
        assert!(!tracker.motion((40, 0), 0));
        assert!(!tracker.motion((0, 0), 4_000));
        assert!(!tracker.motion((10, 0), 8_000));
        assert!(!tracker.motion((10, 0), 12_000));
        assert!(tracker.motion((10, 0), 16_000));
        let press = Pad {
            buttons: pad::B,
            ..Pad::default()
        };
        tracker.controller(&press, 20_000);
        for step in 0..20 {
            assert!(!tracker.motion((10, 10), 24_000 + step * 4_000));
        }
    }

    /// A pinned device never changes.
    #[test]
    fn pinned_stays() {
        let mut tracker = Tracker::new(Device::Controller, Some(Device::Keyboard));
        assert_eq!(tracker.current(), Device::Keyboard);
        let press = Pad {
            buttons: pad::A,
            ..Pad::default()
        };
        assert!(!tracker.controller(&press, 0));
        assert_eq!(tracker.current(), Device::Keyboard);
    }
}
