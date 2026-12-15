//! What the pad cannot press without pressing more, pressed on the game's
//! own keyboard device instead: the wheel switching weapons on foot, where
//! the pad has no button for the next or the previous weapon alone, and the
//! right button aiming from a vehicle, where the pad's aim shares its
//! button with the brake or the weapon wheel. The input thread says here
//! which of these actions its keys hold, a notch of the wheel holding its
//! action a tenth of a second with a gap after, and Ravana's code in the
//! game's input update feeds the device's sources from it, which mappings
//! Ravana gives the game's inputs read.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::context::Micros;

/// An action pressed on the game's keyboard device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Native {
    /// The next weapon.
    NextWeapon,
    /// The previous weapon.
    PreviousWeapon,
    /// Aiming from a vehicle, a car's or a boat's.
    VehicleAim,
}

impl Native {
    /// Every action, in the order of their bits.
    pub const ALL: [Self; 3] = [Self::NextWeapon, Self::PreviousWeapon, Self::VehicleAim];

    /// Its place among [`Native::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::NextWeapon => 0,
            Self::PreviousWeapon => 1,
            Self::VehicleAim => 2,
        }
    }

    /// Its bit among those the keys hold.
    #[must_use]
    pub const fn bit(self) -> u8 {
        1 << self.index()
    }

    /// The offset of its sources from the first of the keyboard device's
    /// sources Ravana's mappings read.
    #[must_use]
    pub const fn slot(self) -> u32 {
        match self {
            Self::NextWeapon => 0,
            Self::PreviousWeapon => 1,
            Self::VehicleAim => 8,
        }
    }

    /// What it does, in a few words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NextWeapon => "next weapon",
            Self::PreviousWeapon => "previous weapon",
            Self::VehicleAim => "aim from the vehicle",
        }
    }

    /// Whether its switch is on.
    #[must_use]
    pub fn wanted(self) -> bool {
        match self {
            Self::NextWeapon | Self::PreviousWeapon => wheel_weapons(),
            Self::VehicleAim => vehicle_aim(),
        }
    }
}

/// Whether the vehicle's aim key aims from a car or a boat without the
/// brake or the weapon wheel, `RAVANA_VEHICLE_AIM`, on unless 0.
fn vehicle_aim() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_VEHICLE_AIM").is_none_or(|value| value != "0"))
}

/// Whether the wheel switches weapons on foot, `RAVANA_WHEEL_WEAPONS`, on
/// unless 0.
fn wheel_weapons() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_WHEEL_WEAPONS").is_none_or(|value| value != "0"))
}

/// The actions whose switches are on, a bit each.
#[must_use]
pub fn wanted() -> u8 {
    Native::ALL
        .into_iter()
        .filter(|native| native.wanted())
        .fold(0, |bits, native| bits | native.bit())
}

/// How long a notch holds its action.
const PULSE: Micros = 100_000;

/// How long after a notch's action lets go the next may start.
const GAP: Micros = 60_000;

/// The most notches waiting their turn.
const QUEUE: usize = 8;

/// The wheel's notches on actions of the keyboard device, each held for
/// [`PULSE`] with [`GAP`] after, so the game reads each as its own press.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pulses {
    /// Notches waiting their turn.
    queue: VecDeque<Native>,
    /// The notch held now, and until when.
    held: Option<(Native, Micros)>,
    /// When the next notch may start.
    free_at: Micros,
}

impl Pulses {
    /// A notch of `native`: it waits its turn, at most [`QUEUE`] waiting; a
    /// notch of another action drops those waiting, as the wheel turned
    /// back.
    pub(crate) fn notch(&mut self, native: Native) {
        if self.queue.front().is_some_and(|waiting| *waiting != native) {
            self.queue.clear();
        }
        if self.queue.len() < QUEUE {
            self.queue.push_back(native);
        }
    }

    /// The action a notch holds at `now`, if any.
    pub(crate) fn at(&mut self, now: Micros) -> Option<Native> {
        if let Some((native, until)) = self.held {
            if now < until {
                return Some(native);
            }
            self.held = None;
            self.free_at = until + GAP;
        }
        if now < self.free_at {
            return None;
        }
        let native = self.queue.pop_front()?;
        self.held = Some((native, now + PULSE));
        Some(native)
    }

    /// Drops every notch, held or waiting.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The actions the keys hold now, a bit each.
static DOWN: AtomicU8 = AtomicU8::new(0);

/// Says the keys hold the actions of `bits` now: called by the input
/// thread after each step.
pub(crate) fn publish(bits: u8) {
    DOWN.store(bits, Ordering::Release);
}

/// The actions the keys hold now, a bit each: for Ravana's code in the
/// game's input update.
#[must_use]
pub fn down() -> u8 {
    DOWN.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::{Native, Pulses};

    /// A notch holds its action a tenth of a second, the next starts 60 ms
    /// after; the wheel turned back drops the notches waiting.
    #[test]
    fn each_notch_is_a_press_of_its_own() {
        let mut pulses = Pulses::default();
        pulses.notch(Native::NextWeapon);
        pulses.notch(Native::NextWeapon);
        assert_eq!(pulses.at(1_000_000), Some(Native::NextWeapon));
        assert_eq!(pulses.at(1_099_000), Some(Native::NextWeapon));
        assert_eq!(pulses.at(1_100_000), None);
        assert_eq!(pulses.at(1_159_000), None);
        assert_eq!(pulses.at(1_160_000), Some(Native::NextWeapon));
        assert_eq!(pulses.at(1_260_000), None);
        assert_eq!(pulses.at(1_400_000), None);
        for _ in 0..3 {
            pulses.notch(Native::NextWeapon);
        }
        assert_eq!(pulses.at(1_400_000), Some(Native::NextWeapon));
        pulses.notch(Native::PreviousWeapon);
        assert_eq!(pulses.at(1_600_000), Some(Native::PreviousWeapon));
        assert_eq!(pulses.at(1_760_000), None, "the rest dropped");
        for _ in 0..20 {
            pulses.notch(Native::NextWeapon);
        }
        let (mut presses, mut was) = (0, false);
        for step in 0..1_000 {
            let held = pulses.at(2_000_000 + step * 10_000).is_some();
            presses += u32::from(held && !was);
            was = held;
        }
        assert_eq!(presses, 8, "eight wait at most");
        pulses.notch(Native::NextWeapon);
        pulses.clear();
        assert_eq!(pulses.at(9_000_000), None);
    }

    /// Each action has a bit and a slot of its own, and what the input
    /// thread says the keys hold is what the game's update reads.
    #[test]
    fn actions_keep_apart() {
        super::publish(Native::VehicleAim.bit());
        assert_eq!(super::down(), Native::VehicleAim.bit());
        super::publish(0);
        assert_eq!(super::down(), 0);
        let bits: u8 = Native::ALL.iter().map(|native| native.bit()).sum();
        assert_eq!(bits, 0b111);
        let mut slots: Vec<u32> = Native::ALL.iter().map(|native| native.slot()).collect();
        slots.dedup();
        assert_eq!(slots.len(), Native::ALL.len());
        assert!(slots.iter().all(|slot| *slot < 0x20));
    }
}
