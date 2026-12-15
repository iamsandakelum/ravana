//! Which device the player used last, for prompts: a controller, a
//! PlayStation pad or the keyboard and mouse. Only deliberate use counts:
//! a key going down, not repeating; a button going down, or a stick or
//! trigger pushed past a mark and let back before it counts again; the
//! mouse moved steadily, not bumped, and not just after a controller was
//! used. Sony's pads are told apart from the XInput pads: a remapper hands
//! a Sony pad's every press on as an XInput pad's too, so an XInput pad's
//! use within `MIRRORED` of a Sony pad's, before or after it, is the
//! Sony pad's. Every device always drives the game. The overlay asks
//! which controller is in use, and whether it is wireless.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use crate::context::Micros;
use crate::key::Key;
use crate::pad::Pad;

/// A device prompts can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    /// An XInput controller, shown with the game's own buttons.
    Controller,
    /// A Sony pad, shown with a PlayStation pad's buttons.
    PlayStation,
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

/// How long after a controller is used motion does not count.
const MOTION_QUIET: Micros = 1_000_000;

/// How far apart a Sony pad's use and an XInput pad's may be and still be
/// one use of the Sony pad.
pub(crate) const MIRRORED: Micros = 150_000;

/// What counts as a deliberate use of a pad: a button going down, a stick
/// or trigger pushed past its mark, each counting again once let back.
#[derive(Debug, Clone)]
struct Use {
    /// Whether each stick and trigger may count again: left stick, right
    /// stick, left trigger, right trigger.
    armed: [bool; 4],
    /// The buttons held last.
    buttons: u32,
}

impl Use {
    /// Nothing held, everything armed.
    const fn new() -> Self {
        Self {
            armed: [true; 4],
            buttons: 0,
        }
    }

    /// Whether `pad` was used since the last read.
    fn used(&mut self, pad: &Pad) -> bool {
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
        pressed || pushed
    }
}

/// The device in use and its changes.
#[derive(Debug, Clone)]
pub struct Tracker {
    /// The device in use.
    current: Device,
    /// The device `RAVANA_PROMPTS` pins, if any.
    pinned: Option<Device>,
    /// Changes so far.
    generation: u64,
    /// The use of every pad the game reads, as one.
    pads: Use,
    /// The use of Sony's pads, apart.
    sony: Use,
    /// When a Sony pad was last used.
    sony_at: Option<Micros>,
    /// When an XInput pad's use began to wait for a Sony pad's within
    /// `MIRRORED`, while one is read.
    waiting: Option<Micros>,
    /// When a controller was last used.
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
            pads: Use::new(),
            sony: Use::new(),
            sony_at: None,
            waiting: None,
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

    /// The device used last, as prompts follow it; none while prompts are
    /// pinned to one device, which then says nothing of use.
    #[must_use]
    pub(crate) const fn used_last(&self) -> Option<Device> {
        if self.pinned.is_some() {
            None
        } else {
            Some(self.current)
        }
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

    /// The pads the game reads, as one, read `pad` at `now`, and Sony's
    /// pads read `sony` on their own, none while no Sony pad is read; true
    /// when the device changed. A Sony pad's use, or an XInput pad's within
    /// `MIRRORED` after one, makes the device the PlayStation pad. Any
    /// other XInput pad's use makes it the controller: at once while no
    /// Sony pad is read, else once `MIRRORED` passes with no Sony pad's
    /// use.
    pub fn controller(&mut self, pad: &Pad, sony: Option<&Pad>, now: Micros) -> bool {
        let used = self.pads.used(pad);
        let by_sony = if let Some(sony) = sony {
            self.sony.used(sony)
        } else {
            self.sony = Use::new();
            false
        };
        if used || by_sony {
            self.controller_at = Some(now);
        }
        if by_sony {
            self.sony_at = Some(now);
            self.waiting = None;
            return self.using(Device::PlayStation);
        }
        let mirrored = self
            .sony_at
            .is_some_and(|at| now.saturating_sub(at) <= MIRRORED);
        if used && mirrored {
            return self.using(Device::PlayStation);
        }
        if used && sony.is_some() {
            self.waiting.get_or_insert(now);
        }
        let waited = self
            .waiting
            .is_some_and(|at| now.saturating_sub(at) > MIRRORED);
        if waited || (used && sony.is_none()) {
            self.waiting = None;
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
        self.waiting = None;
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
            self.waiting = None;
            return self.using(Device::Keyboard);
        }
        false
    }
}

/// A controller's model, as the overlay names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// An XInput controller.
    Xbox,
    /// The PlayStation 4's pad.
    DualShock4,
    /// The PlayStation 5's pad, the Edge among them.
    DualSense,
}

/// The controller in use, as the overlay shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gamepad {
    /// Its model.
    pub model: Model,
    /// Whether it is connected without a wire: over Bluetooth or a
    /// wireless adapter.
    pub wireless: bool,
}

/// The XInput slots: a bit for each connected in the low four, and a bit
/// for each connected without a wire in the high four.
static XINPUT: AtomicU8 = AtomicU8::new(0);

/// Notes the XInput pad in `slot`, 0 to 3: connected, and whether without
/// a wire, or none for gone.
pub(crate) fn xinput_slot(slot: u32, wireless: Option<bool>) {
    let (connected, unwired) = (1_u8 << (slot & 3), 0x10_u8 << (slot & 3));
    match wireless {
        None => XINPUT.fetch_and(!(connected | unwired), Ordering::AcqRel),
        Some(false) => {
            XINPUT.fetch_and(!unwired, Ordering::AcqRel);
            XINPUT.fetch_or(connected, Ordering::AcqRel)
        }
        Some(true) => XINPUT.fetch_or(connected | unwired, Ordering::AcqRel),
    };
}

/// The controller in use, the device being `device`, the XInput slots
/// `slots` as [`XINPUT`] holds them, and `sony` the Sony pad read first:
/// the Sony pad while it is the PlayStation pad; the lowest XInput slot
/// connected while it is the controller, else the Sony pad; none while the
/// keyboard and mouse are in use.
fn gamepad_of(
    device: Device,
    slots: u8,
    sony: Option<(crate::sony::Model, bool)>,
) -> Option<Gamepad> {
    let sony = sony.map(|(model, wireless)| Gamepad {
        model: match model {
            crate::sony::Model::DualShock4 => Model::DualShock4,
            crate::sony::Model::DualSense => Model::DualSense,
        },
        wireless,
    });
    let connected = slots & 0x0F;
    let xinput = (connected != 0).then(|| Gamepad {
        model: Model::Xbox,
        wireless: slots & (0x10 << connected.trailing_zeros()) != 0,
    });
    match device {
        Device::Keyboard => None,
        Device::PlayStation => sony,
        Device::Controller => xinput.or(sony),
    }
}

/// The controller in use, for the overlay; none while the keyboard and
/// mouse are in use, or no controller is known.
#[must_use]
pub fn gamepad() -> Option<Gamepad> {
    gamepad_of(
        current(),
        XINPUT.load(Ordering::Acquire),
        crate::sony::first(),
    )
}

/// The device in use, as published: 0 a controller, 1 the keyboard, 2 a
/// PlayStation pad.
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The count of changes of the device, as published.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Whether a device has been published yet.
static KNOWN: AtomicBool = AtomicBool::new(false);

/// Publishes `device`, the `generation`th change.
pub fn publish(device: Device, generation: u64) {
    let code = match device {
        Device::Controller => 0,
        Device::Keyboard => 1,
        Device::PlayStation => 2,
    };
    CURRENT.store(code, Ordering::Release);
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
    match CURRENT.load(Ordering::Acquire) {
        1 => Device::Keyboard,
        2 => Device::PlayStation,
        _ => Device::Controller,
    }
}

/// The count of changes of the device.
#[must_use]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{Device, Gamepad, MIRRORED, Model, Tracker, XINPUT, gamepad_of, xinput_slot};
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
        assert!(tracker.controller(&press, None, 0));
        assert!(!tracker.controller(&press, None, 4_000));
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
        assert!(tracker.controller(&stick(0.55), None, 0));
        tracker.key_down(Key::named("W").unwrap());
        assert!(!tracker.controller(&stick(0.45), None, 1));
        assert!(!tracker.controller(&stick(0.55), None, 2));
        assert!(!tracker.controller(&stick(0.2), None, 3));
        assert!(tracker.controller(&stick(0.6), None, 4));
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
        tracker.controller(&press, None, 20_000);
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
        assert!(!tracker.controller(&press, None, 0));
        assert_eq!(tracker.current(), Device::Keyboard);
    }

    /// A Sony pad's press shows a PlayStation pad's buttons, and the same
    /// press a remapper hands on as an XInput pad's, just before or after
    /// it, does not switch away from them.
    #[test]
    fn a_sony_pad_shows_its_own_buttons() {
        let mut tracker = Tracker::new(Device::Keyboard, None);
        let press = Pad {
            buttons: pad::A,
            ..Pad::default()
        };
        let rest = Pad::default();
        assert!(tracker.controller(&press, Some(&press), 0));
        assert_eq!(tracker.current(), Device::PlayStation);
        assert!(!tracker.controller(&rest, Some(&rest), 4_000));
        assert!(!tracker.controller(&press, Some(&rest), 1_000_000));
        assert!(!tracker.controller(&press, Some(&press), 1_004_000));
        assert!(!tracker.controller(&rest, Some(&rest), 1_400_000));
        assert_eq!(tracker.current(), Device::PlayStation);
        assert!(!tracker.controller(&press, Some(&rest), 1_500_000));
        assert_eq!(tracker.current(), Device::PlayStation);
        assert_eq!(tracker.generation(), 1);
    }

    /// An XInput pad's press while a Sony pad sits unused switches to the
    /// controller once no Sony press has come within the window; with no
    /// Sony pad read it switches at once; a key pressed meanwhile wins.
    #[test]
    fn an_xinput_pad_waits_for_a_mirror() {
        let mut tracker = Tracker::new(Device::PlayStation, None);
        let press = Pad {
            buttons: pad::B,
            ..Pad::default()
        };
        let rest = Pad::default();
        assert!(!tracker.controller(&press, Some(&rest), 0));
        assert!(!tracker.controller(&rest, Some(&rest), MIRRORED));
        assert!(tracker.controller(&rest, Some(&rest), MIRRORED + 4_000));
        assert_eq!(tracker.current(), Device::Controller);
        let mut tracker = Tracker::new(Device::PlayStation, None);
        assert!(tracker.controller(&press, None, 0));
        assert_eq!(tracker.current(), Device::Controller);
        let mut tracker = Tracker::new(Device::PlayStation, None);
        assert!(!tracker.controller(&press, Some(&rest), 0));
        assert!(tracker.key_down(Key::named("W").unwrap()));
        assert!(!tracker.controller(&rest, Some(&rest), MIRRORED + 4_000));
        assert_eq!(tracker.current(), Device::Keyboard);
    }

    /// The overlay's controller is the Sony pad while it is the PlayStation
    /// pad, the lowest XInput slot while the controller is in use, the Sony
    /// pad when no XInput pad is connected, and none for the keyboard.
    #[test]
    fn names_the_controller_in_use() {
        let sony = Some((crate::sony::Model::DualSense, true));
        let both_slots = 0b0010_0011;
        assert_eq!(
            gamepad_of(Device::PlayStation, both_slots, sony),
            Some(Gamepad {
                model: Model::DualSense,
                wireless: true
            })
        );
        assert_eq!(
            gamepad_of(Device::Controller, both_slots, sony),
            Some(Gamepad {
                model: Model::Xbox,
                wireless: false
            })
        );
        assert_eq!(
            gamepad_of(Device::Controller, 0b0010_0010, None),
            Some(Gamepad {
                model: Model::Xbox,
                wireless: true
            })
        );
        assert_eq!(
            gamepad_of(Device::Controller, 0, sony).map(|pad| pad.model),
            Some(Model::DualSense)
        );
        assert_eq!(gamepad_of(Device::Keyboard, both_slots, sony), None);
        assert_eq!(gamepad_of(Device::PlayStation, both_slots, None), None);
    }

    /// A slot noted connected without a wire sets both its bits, connected
    /// with one only the first, and gone neither.
    #[test]
    fn notes_xinput_slots() {
        let bits = || XINPUT.load(Ordering::Acquire) & 0b0100_0100;
        xinput_slot(2, Some(true));
        assert_eq!(bits(), 0b0100_0100);
        xinput_slot(2, Some(false));
        assert_eq!(bits(), 0b0000_0100);
        xinput_slot(2, None);
        assert_eq!(bits(), 0);
    }
}
