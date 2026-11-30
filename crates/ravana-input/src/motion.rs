//! The mouse's motion where the game reads a stick: until the mouse turns
//! the camera itself, a stick pushed by the mouse's speed, and on the
//! weapon and radio wheels a pointer whose direction picks the slot.

use crate::context::Micros;

/// The speed that pushes a stick fully at sensitivity 1, in counts a
/// second.
const FULL_SPEED: f32 = 3_700.0;

/// How quickly the stick follows the mouse's speed, in seconds.
const EASE: f32 = 0.020;

/// How long the mouse is still before the stick centres.
const STILL: Micros = 40_000;

/// The least the stick moves for any motion, past the game's dead zone.
const FLOOR: f32 = 0.24;

/// The wheel pointer's dead zone.
const WHEEL_DEAD: f32 = 0.28;

/// The least the wheel pointer pushes outside its dead zone, past the
/// game's own threshold.
const WHEEL_LEAST: f32 = 0.9;

/// Counts the wheel pointer moves per unit at sensitivity 1.
const WHEEL_COUNTS: f32 = 125.0;

/// A notch of the mouse wheel, in the units Windows reports it in.
const NOTCH: i32 = 120;

/// The mouse wheel's units not yet a whole notch: a wheel that turns
/// smoothly reports a notch in many small steps.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wheel {
    /// Units turned, away from the player positive.
    vertical: i32,
    /// Units tilted, right positive.
    horizontal: i32,
}

impl Wheel {
    /// Turns the wheel by `delta` units; the whole notches turned, away
    /// from the player positive.
    pub fn turn(&mut self, delta: i32) -> i32 {
        notches(&mut self.vertical, delta)
    }

    /// Tilts the wheel by `delta` units; the whole notches tilted, right
    /// positive.
    pub fn tilt(&mut self, delta: i32) -> i32 {
        notches(&mut self.horizontal, delta)
    }
}

/// Adds `delta` to the units left over in `rest` and takes out the whole
/// notches; a turn the other way drops what was left over.
fn notches(rest: &mut i32, delta: i32) -> i32 {
    if delta == 0 {
        return 0;
    }
    if delta.signum() != rest.signum() {
        *rest = 0;
    }
    *rest = rest.saturating_add(delta);
    let whole = *rest / NOTCH;
    *rest %= NOTCH;
    whole
}

/// A stick pushed by the mouse's speed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Speed {
    /// The eased speed, right and up, in stick units.
    velocity: (f32, f32),
    /// When the mouse last moved.
    moved: Option<Micros>,
    /// When it was last stepped.
    last: Option<Micros>,
}

impl Speed {
    /// Takes the motion `(dx, dy)`, right and down, at `now`, at
    /// `sensitivity`; the stick, right and up.
    pub fn step(&mut self, (dx, dy): (i32, i32), now: Micros, sensitivity: f32) -> (f32, f32) {
        let elapsed = self
            .last
            .map_or(4_000, |last| now.saturating_sub(last).max(1));
        self.last = Some(now);
        if dx != 0 || dy != 0 {
            self.moved = Some(now);
        }
        if self
            .moved
            .is_none_or(|moved| now.saturating_sub(moved) >= STILL)
        {
            *self = Self {
                last: self.last,
                ..Self::default()
            };
            return (0.0, 0.0);
        }
        let seconds = seconds(elapsed);
        let weight = 1.0 - (-seconds / EASE).exp();
        let target = |counts: i32| counts_f32(counts) * sensitivity / (FULL_SPEED * seconds);
        self.velocity.0 += weight * (target(dx) - self.velocity.0);
        self.velocity.1 += weight * (target(-dy) - self.velocity.1);
        let length = self.velocity.0.hypot(self.velocity.1);
        if length <= 0.001 {
            return (0.0, 0.0);
        }
        let gain = (FLOOR + (1.0 - FLOOR) * length.min(1.0)) / length;
        (self.velocity.0 * gain, self.velocity.1 * gain)
    }

    /// Centres the stick and forgets the motion.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The wheels' pointer: kept inside the unit circle, centred in its dead
/// zone, and pushed at least nine tenths of the way out beyond it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pointer {
    /// Where it is, right and up.
    at: (f32, f32),
}

impl Pointer {
    /// Moves by `(dx, dy)`, right and down, at `sensitivity`; the stick.
    pub fn step(&mut self, (dx, dy): (i32, i32), sensitivity: f32) -> (f32, f32) {
        let scale = sensitivity / WHEEL_COUNTS;
        self.at.0 += counts_f32(dx) * scale;
        self.at.1 -= counts_f32(dy) * scale;
        let length = self.at.0.hypot(self.at.1);
        if length > 1.0 {
            self.at = (self.at.0 / length, self.at.1 / length);
        }
        let length = length.min(1.0);
        if length < WHEEL_DEAD {
            return (0.0, 0.0);
        }
        let out = length.clamp(WHEEL_LEAST, 1.0) / length;
        (self.at.0 * out, self.at.1 * out)
    }

    /// Back to the centre, as when a wheel opens.
    pub fn reset(&mut self) {
        self.at = (0.0, 0.0);
    }
}

/// `micros` as seconds.
#[expect(clippy::cast_precision_loss, reason = "a short span of time")]
fn seconds(micros: Micros) -> f32 {
    micros as f32 / 1_000_000.0
}

/// A count of motion as a float.
#[expect(clippy::cast_precision_loss, reason = "counts of one step")]
fn counts_f32(counts: i32) -> f32 {
    counts as f32
}

#[cfg(test)]
mod tests {
    use super::{Pointer, Speed, Wheel};

    /// Whole notches count at once, parts of one add up, a smooth wheel's
    /// small steps make notches, and turning back drops what was left.
    #[test]
    fn wheel_counts_notches() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.turn(360), 3);
        assert_eq!(wheel.turn(-120), -1);
        assert_eq!(wheel.turn(60), 0);
        assert_eq!(wheel.turn(60), 1);
        let steps: i32 = (0..16).map(|_| wheel.turn(-15)).sum();
        assert_eq!(steps, -2);
        assert_eq!(wheel.turn(-90), 0);
        assert_eq!(wheel.turn(60), 0);
        assert_eq!(wheel.turn(60), 1);
        assert_eq!(wheel.turn(0), 0);
        assert_eq!(wheel.tilt(-240), -2);
        assert_eq!(wheel.turn(0), 0);
    }

    /// Motion pushes the stick its way, up being up, at least past the
    /// floor; stillness centres it.
    #[test]
    fn speed_pushes_and_centres() {
        let mut speed = Speed::default();
        let mut stick = (0.0, 0.0);
        for step in 0..10 {
            stick = speed.step((10, -2), 1_000_000 + step * 4_000, 4.0);
        }
        assert!(stick.0 > 0.24 && stick.1 > 0.0, "{stick:?}");
        assert!(stick.0.hypot(stick.1) <= 1.0 + 1e-4);
        let small = Speed::default().step((1, 0), 4_000, 4.0);
        assert!(small.0 >= 0.24 - 1e-4, "{small:?}");
        assert_eq!(speed.step((0, 0), 1_200_000, 4.0), (0.0, 0.0));
    }

    /// The pointer stays still in its dead zone and pushes far outside it,
    /// never past the rim.
    #[test]
    fn pointer_picks_a_direction() {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.step((20, 0), 1.0), (0.0, 0.0));
        let out = pointer.step((40, 0), 1.0);
        assert!(out.0 >= 0.9 && out.1 == 0.0, "{out:?}");
        let rim = pointer.step((0, -1000), 1.0);
        assert!(
            (rim.0.hypot(rim.1) - 1.0).abs() < 1e-4 && rim.1 > 0.9,
            "{rim:?}"
        );
        pointer.reset();
        assert_eq!(pointer.step((0, 0), 1.0), (0.0, 0.0));
    }
}
