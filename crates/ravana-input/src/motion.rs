//! The mouse's motion where the game reads a stick: until the mouse turns
//! the camera itself, a stick pushed by the mouse's speed over each frame
//! the game reads, and on the weapon and radio wheels a pointer whose
//! direction picks the slot.

use crate::action::Control;
use crate::context::{Context, Micros};
use crate::layer::{Layer, Stack};
use crate::pad::Pad;
use crate::settings::{Mouse, MouseIn, UnarmedClick};

/// The speed that pushes a stick fully at sensitivity 1, in counts a
/// second: at the default 4, 600 counts a second, a slow sweep.
const FULL_SPEED: f32 = 2_400.0;

/// The shortest time a speed is taken over, so the first report after the
/// game reads the pad does not make it leap.
const SHORTEST: Micros = 8_000;

/// The longest time a speed is taken over while the game reads nothing.
const LONGEST: Micros = 250_000;

/// The least the stick moves for any motion: where the game's dead zone
/// ends, so the slowest motion turns the camera slowly rather than not at
/// all.
const FLOOR: f32 = 0.24;

/// A trigger pulled at least this far aims.
const AIM_PULL: f32 = 0.5;

/// Degrees of turn a count at sensitivity 1, as most PC games count it.
const DEGREES_PER_COUNT: f32 = 0.022;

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

/// How the mouse turns the camera in the situation at hand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The sensitivity, times the situation's factor.
    pub scale: f32,
    /// Whether moving the mouse up looks down.
    pub invert_y: bool,
}

impl Look {
    /// The look `mouse` gives on the base layer `layer`, `aiming` or not:
    /// the vehicles' factor in any seat of a vehicle, the aiming factor
    /// while aiming out of one.
    #[must_use]
    pub fn new(mouse: &Mouse, layer: Layer, aiming: bool) -> Self {
        let factor = match layer {
            Layer::Driving | Layer::Bicycle | Layer::Aircraft | Layer::Passenger => mouse.vehicles,
            Layer::Aiming => mouse.aiming,
            _ if aiming => mouse.aiming,
            _ => 1.0,
        };
        Self {
            scale: mouse.sensitivity * factor,
            invert_y: mouse.invert_y,
        }
    }

    /// The camera's turn for a count of motion, in radians: at the
    /// default sensitivity 4, 0.088 degrees, a whole turn in 4091 counts.
    #[must_use]
    pub(crate) fn radians_per_count(self) -> f32 {
        (self.scale * DEGREES_PER_COUNT).to_radians()
    }

    /// The motion `(dx, dy)`, right and down, as right and up, up being
    /// down when inverted.
    #[must_use]
    pub(crate) fn upright(self, (dx, dy): (f32, f32)) -> (f32, f32) {
        if self.invert_y { (dx, dy) } else { (dx, -dy) }
    }
}

/// Whether the mouse drives the left stick on the base layer `layer`
/// rather than the camera: in the pilot's seat when `mouse` flies, at the
/// wheel when it steers, and in neither while a free-look key is held,
/// `looking`.
#[must_use]
pub(crate) fn steers(mouse: &Mouse, layer: Layer, looking: bool) -> bool {
    let moves = match layer {
        Layer::Aircraft => mouse.flight,
        Layer::Driving => mouse.steering,
        _ => MouseIn::Camera,
    };
    moves == MouseIn::Stick && !looking
}

/// Whether a held left button also punches: `mouse` asking for it, on foot
/// with nothing over it and no soft menu, `context`, and the hands known
/// to be empty, `unarmed`; never while a weapon is in hand or unread.
#[must_use]
pub(crate) fn punches(mouse: &Mouse, context: Context, unarmed: Option<bool>) -> bool {
    mouse.unarmed_click == UnarmedClick::Melee
        && context.stack == Stack::Base(Layer::OnFoot, None)
        && !context.soft_menu
        && unarmed == Some(true)
}

/// How far `pad` pulls the trigger `trigger`: the right one's pull for
/// the right trigger, the left one's for any other.
pub(crate) const fn pull(pad: &Pad, trigger: Control) -> f32 {
    match trigger {
        Control::RightTrigger => pad.right_trigger,
        _ => pad.left_trigger,
    }
}

/// Whether a pad's left trigger, `left_trigger`, aims.
#[must_use]
pub(crate) fn aims(left_trigger: f32) -> bool {
    left_trigger >= AIM_PULL
}

/// A stick pushed by the mouse's speed over the frame the game is in: the
/// motion since the game last read the pad over the time since, so the
/// game sees each frame's motion whole at any frame rate, a flick shorter
/// than a frame included, and the stick centres once the game has read
/// the last motion.
#[derive(Debug, Clone, Copy, Default)]
pub struct Speed {
    /// The motion since the speed's span opened, right and down.
    counts: (i32, i32),
    /// When the span opened: when the game last read the pad, or later
    /// when it reads nothing.
    opened: Option<Micros>,
}

impl Speed {
    /// Takes the motion `(dx, dy)`, right and down, at `now`, the game
    /// having last read the pad at `read`, as `look` turns; the stick,
    /// right and up.
    pub fn step(
        &mut self,
        (dx, dy): (i32, i32),
        now: Micros,
        read: Micros,
        look: Look,
    ) -> (f32, f32) {
        let opened = match self.opened {
            Some(opened) if read <= opened && now.saturating_sub(opened) <= LONGEST => opened,
            _ => {
                self.counts = (0, 0);
                let opened = if now.saturating_sub(read) <= LONGEST {
                    read.min(now)
                } else {
                    now
                };
                self.opened = Some(opened);
                opened
            }
        };
        self.counts = (
            self.counts.0.saturating_add(dx),
            self.counts.1.saturating_add(dy),
        );
        if self.counts == (0, 0) {
            return (0.0, 0.0);
        }
        let span = seconds(now.saturating_sub(opened).max(SHORTEST));
        let scale = look.scale / (FULL_SPEED * span);
        let (x, y) = look.upright((
            counts_f32(self.counts.0) * scale,
            counts_f32(self.counts.1) * scale,
        ));
        let length = x.hypot(y);
        if length <= f32::EPSILON {
            return (0.0, 0.0);
        }
        let gain = (FLOOR + (1.0 - FLOOR) * length.min(1.0)) / length;
        (x * gain, y * gain)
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

/// The mouse's motion a flick takes, in counts, before it pushes the
/// stick.
const FLICK_COUNTS: f32 = 140.0;

/// How long a flick holds the stick out, long enough for the game to read
/// it at its slowest frames.
const FLICK_PUSH: Micros = 120_000;

/// How long the stick rests at the centre after a flick, its motion
/// dropped, so one flick moves one step.
const FLICK_REST: Micros = 150_000;

/// How long motion short of a flick is kept before it is forgotten, so a
/// slow drift never adds up to a push.
const FLICK_FORGET: Micros = 250_000;

/// The mouse on a menu the right stick steps through, the vehicle's radio
/// and vehicle menu: each flick, a quick move past [`FLICK_COUNTS`], pushes
/// the stick all the way its larger part points for [`FLICK_PUSH`], then
/// the stick rests at the centre for [`FLICK_REST`], so one flick moves the
/// menu one step and a held mouse never keeps it moving.
#[derive(Debug, Clone, Copy, Default)]
pub struct Flick {
    /// The motion gathered since the last push or rest, right and up.
    gathered: (f32, f32),
    /// When motion was last gathered.
    gathered_at: Micros,
    /// The push held now and when it began.
    pushing: Option<((f32, f32), Micros)>,
    /// Until when the stick rests at the centre.
    resting_until: Micros,
}

impl Flick {
    /// Takes `(dx, dy)`, right and down, at `now`; the stick.
    pub fn step(&mut self, (dx, dy): (i32, i32), now: Micros) -> (f32, f32) {
        if let Some((push, since)) = self.pushing {
            if now.saturating_sub(since) < FLICK_PUSH {
                return push;
            }
            self.pushing = None;
            self.resting_until = now + FLICK_REST;
            self.gathered = (0.0, 0.0);
        }
        if now < self.resting_until {
            return (0.0, 0.0);
        }
        if dx == 0 && dy == 0 {
            if now.saturating_sub(self.gathered_at) >= FLICK_FORGET {
                self.gathered = (0.0, 0.0);
            }
            return (0.0, 0.0);
        }
        self.gathered.0 += counts_f32(dx);
        self.gathered.1 -= counts_f32(dy);
        self.gathered_at = now;
        let (x, y) = self.gathered;
        if x.abs().max(y.abs()) < FLICK_COUNTS {
            return (0.0, 0.0);
        }
        let push = if x.abs() >= y.abs() {
            (x.signum(), 0.0)
        } else {
            (0.0, y.signum())
        };
        self.pushing = Some((push, now));
        self.gathered = (0.0, 0.0);
        push
    }

    /// Back to the centre, the motion and any push forgotten.
    pub fn reset(&mut self) {
        *self = Self::default();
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

/// Whether the left button presses the melee attack too, as `wanted` asks
/// now: a change waits while the button is `held`, keeping what it
/// pressed `before`, so a held button never starts or stops punching as
/// the game turns its fight's inputs on and off under it.
pub(crate) const fn punch_held(wanted: bool, held: bool, before: Option<bool>) -> bool {
    match before {
        Some(before) if held => before,
        _ => wanted,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FLICK_PUSH, FLICK_REST, Flick, Look, Pointer, Speed, Wheel, aims, pull, punch_held,
        punches, steers,
    };
    use crate::action::Control;
    use crate::context::Context;
    use crate::context::Micros;
    use crate::layer::Layer;
    use crate::layer::Stack;
    use crate::pad::Pad;
    use crate::settings::UnarmedClick;
    use crate::settings::{Mouse, MouseIn};

    /// The input thread's step, 4 ms.
    const STEP: Micros = 4_000;

    /// The look at the default settings on foot.
    fn on_foot() -> Look {
        Look::new(&Mouse::default(), Layer::OnFoot, false)
    }

    /// Runs `frames` frames of `frame` microseconds, the game reading the
    /// pad 2 ms into each, the input thread stepping every 4 ms with the
    /// motion `motion` gives its step number; the stick each read took.
    fn play(
        speed: &mut Speed,
        look: Look,
        frame: Micros,
        frames: u64,
        motion: impl Fn(u64) -> (i32, i32),
    ) -> Vec<(f32, f32)> {
        let start: Micros = 10_000_000;
        let reads: Vec<Micros> = (0..=frames).map(|n| start + n * frame + 2_000).collect();
        let mut taken = Vec::new();
        let mut stick = (0.0, 0.0);
        let mut next = 1;
        let mut step = 0;
        while next < reads.len() {
            let now = start + step * STEP;
            while next < reads.len() && reads[next] < now {
                taken.push(stick);
                next += 1;
            }
            let read = reads
                .iter()
                .copied()
                .filter(|&at| at <= now)
                .max()
                .unwrap_or(0);
            stick = speed.step(motion(step), now, read, look);
            step += 1;
        }
        taken
    }

    /// At 5 frames a second, a flick of 32 ms is read whole by the frame
    /// it falls in, at the full stick, though the mouse was still for most
    /// of the frame; the next frame's read finds the stick centred.
    #[test]
    fn a_flick_reaches_the_full_stick_at_a_low_frame_rate() {
        let mut speed = Speed::default();
        let flick = |step: u64| {
            if (10..18).contains(&step) {
                (30, 0)
            } else {
                (0, 0)
            }
        };
        let taken = play(&mut speed, on_foot(), 200_000, 3, flick);
        assert_eq!(taken.len(), 3);
        assert!(
            (taken[0].0 - 1.0).abs() < 1e-4 && taken[0].1.abs() < 1e-6,
            "{taken:?}"
        );
        assert_eq!(taken[1], (0.0, 0.0));
        assert_eq!(taken[2], (0.0, 0.0));
    }

    /// A slow drift turns slowly, just past the game's dead zone, and a
    /// steadier one a little faster, each the same frame after frame.
    #[test]
    fn small_motions_stay_small() {
        let mut speed = Speed::default();
        let crawl = |step: u64| {
            if step.is_multiple_of(10) {
                (1, 0)
            } else {
                (0, 0)
            }
        };
        let taken = play(&mut speed, on_foot(), 40_000, 8, crawl);
        for stick in &taken[1..] {
            assert!(stick.0 > 0.24 && stick.0 < 0.3, "{taken:?}");
        }
        let mut speed = Speed::default();
        let drift = play(&mut speed, on_foot(), 40_000, 8, |_| (1, 0));
        for stick in &drift[1..] {
            assert!(stick.0 > 0.5 && stick.0 < 0.65, "{drift:?}");
        }
    }

    /// The stick is the frame's average speed: half the full speed reads
    /// as the stick halfway past the dead zone.
    #[test]
    fn the_stick_is_the_frames_average_speed() {
        let mut speed = Speed::default();
        let half = Look {
            scale: 0.48,
            invert_y: false,
        };
        let taken = play(&mut speed, half, 40_000, 6, |_| (10, 0));
        for stick in &taken[1..] {
            let expected = 0.24 + 0.76 * (100.0 / 0.038 * 0.48 / 2_400.0);
            assert!((stick.0 - expected).abs() < 0.01, "{stick:?} {expected}");
        }
    }

    /// Up is up, and down when inverted; the stick never passes the rim.
    #[test]
    fn up_is_up_unless_inverted() {
        let mut speed = Speed::default();
        let up = speed.step((0, -50), 1_000_000, 1_000_000, on_foot());
        assert!(up.0.abs() < 1e-6 && (up.1 - 1.0).abs() < 1e-4, "{up:?}");
        let inverted = Look {
            invert_y: true,
            ..on_foot()
        };
        let mut speed = Speed::default();
        let down = speed.step((0, -50), 1_000_000, 1_000_000, inverted);
        assert!((down.1 + 1.0).abs() < 1e-4, "{down:?}");
        let mut speed = Speed::default();
        let far = speed.step((5_000, 5_000), 1_000_000, 1_000_000, on_foot());
        assert!((far.0.hypot(far.1) - 1.0).abs() < 1e-4, "{far:?}");
    }

    /// While the game reads nothing, motion older than a quarter second no
    /// longer counts, and a reset forgets it all.
    #[test]
    fn a_stall_forgets_old_motion() {
        let mut speed = Speed::default();
        let look = on_foot();
        let first = speed.step((40, 0), 1_000_000, 1_000_000, look);
        assert!(first.0 > 0.9, "{first:?}");
        let later = speed.step((0, 0), 1_300_000, 1_000_000, look);
        assert_eq!(later, (0.0, 0.0));
        let again = speed.step((1, 0), 1_304_000, 1_000_000, look);
        assert!(again.0 > 0.24 && again.0 < 0.5, "{again:?}");
        speed.reset();
        assert_eq!(speed.step((0, 0), 1_308_000, 1_000_000, look), (0.0, 0.0));
    }

    /// The vehicles' factor counts in every seat of a vehicle, the aiming
    /// factor while aiming on foot or as the game says; a count turns 0.022
    /// degrees at sensitivity 1; up is up unless inverted; the trigger aims
    /// past halfway.
    #[test]
    fn looks_follow_the_situation() {
        let mouse = Mouse {
            aiming: 0.5,
            vehicles: 2.0,
            ..Mouse::default()
        };
        let scale = |layer, aiming| Look::new(&mouse, layer, aiming).scale;
        assert!((scale(Layer::OnFoot, false) - 4.0).abs() < 1e-6);
        assert!((scale(Layer::OnFoot, true) - 2.0).abs() < 1e-6);
        assert!((scale(Layer::Aiming, false) - 2.0).abs() < 1e-6);
        assert!((scale(Layer::Driving, true) - 8.0).abs() < 1e-6);
        assert!((scale(Layer::Passenger, false) - 8.0).abs() < 1e-6);
        assert!((scale(Layer::Aircraft, false) - 8.0).abs() < 1e-6);
        let one = Look {
            scale: 1.0,
            invert_y: false,
        };
        assert!((one.radians_per_count() - 0.022_f32.to_radians()).abs() < 1e-9);
        assert_eq!(one.upright((2.0, 3.0)), (2.0, -3.0));
        let inverted = Look {
            invert_y: true,
            ..one
        };
        assert_eq!(inverted.upright((2.0, 3.0)), (2.0, 3.0));
        assert!(aims(0.5) && aims(1.0) && !aims(0.49));
    }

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

    /// The pull read is the aim trigger's: the right trigger's for the
    /// right one, the left trigger's otherwise.
    #[test]
    fn the_pull_is_the_aim_triggers() {
        let pad = Pad {
            left_trigger: 0.25,
            right_trigger: 0.75,
            ..Pad::default()
        };
        assert!((pull(&pad, Control::RightTrigger) - 0.75).abs() < f32::EPSILON);
        assert!((pull(&pad, Control::LeftTrigger) - 0.25).abs() < f32::EPSILON);
    }

    /// The mouse flies in the pilot's seat and steers at the wheel only
    /// when set to, nowhere else, and a free-look key gives it back to the
    /// camera.
    #[test]
    fn flies_and_steers_when_set() {
        let mut mouse = Mouse::default();
        assert!(!steers(&mouse, Layer::Aircraft, false));
        mouse.flight = MouseIn::Stick;
        assert!(steers(&mouse, Layer::Aircraft, false));
        assert!(!steers(&mouse, Layer::Aircraft, true));
        assert!(!steers(&mouse, Layer::Driving, false));
        mouse.steering = MouseIn::Stick;
        assert!(steers(&mouse, Layer::Driving, false));
        assert!(!steers(&mouse, Layer::OnFoot, false));
        assert!(!steers(&mouse, Layer::Passenger, false));
    }

    /// The left button punches on foot with empty hands only, not with a
    /// weapon, an unread weapon, the wheel open, in a vehicle or when the
    /// setting says it only attacks.
    #[test]
    fn punches_with_empty_hands_on_foot() {
        let mut mouse = Mouse::default();
        let at = |stack| Context {
            stack,
            soft_menu: false,
        };
        let on_foot = at(Stack::Base(Layer::OnFoot, None));
        assert!(punches(&mouse, on_foot, Some(true)));
        assert!(!punches(&mouse, on_foot, Some(false)));
        assert!(!punches(&mouse, on_foot, None));
        assert!(!punches(
            &mouse,
            at(Stack::Base(Layer::OnFoot, Some(Layer::Wheel))),
            Some(true)
        ));
        assert!(!punches(
            &mouse,
            at(Stack::Base(Layer::Driving, None)),
            Some(true)
        ));
        mouse.unarmed_click = UnarmedClick::Attack;
        assert!(!punches(&mouse, on_foot, Some(true)));
    }

    /// The melee route follows what is asked while the left button is up,
    /// and keeps what it pressed while the button is held, the first
    /// step taking what is asked either way.
    #[test]
    fn a_held_button_keeps_its_route() {
        assert!(punch_held(true, false, Some(false)));
        assert!(!punch_held(false, false, Some(true)));
        assert!(!punch_held(true, true, Some(false)));
        assert!(punch_held(false, true, Some(true)));
        assert!(punch_held(true, true, None));
        assert!(!punch_held(false, true, None));
    }

    /// A flick pushes the stick all the way its larger part points, holds
    /// it out for the push, then rests at the centre and drops motion
    /// meanwhile, so one flick is one step; motion short of a flick pushes
    /// nothing and a slow drift is forgotten.
    #[test]
    fn a_flick_pushes_the_stick_once() {
        let mut flick = Flick::default();
        assert_eq!(flick.step((10, -60), 1_000), (0.0, 0.0));
        assert_eq!(flick.step((10, -100), 2_000), (0.0, 1.0));
        assert_eq!(flick.step((0, 0), 2_000 + FLICK_PUSH - 1), (0.0, 1.0));
        assert_eq!(flick.step((0, -400), 2_000 + FLICK_PUSH), (0.0, 0.0));
        assert_eq!(
            flick.step((0, -400), 2_000 + FLICK_PUSH + FLICK_REST - 1),
            (0.0, 0.0)
        );
        let after = 2_000 + FLICK_PUSH + FLICK_REST;
        let counts = 141;
        assert_eq!(flick.step((counts, 5), after), (1.0, 0.0));
        let mut slow = Flick::default();
        assert_eq!(slow.step((100, 0), 1_000), (0.0, 0.0));
        assert_eq!(slow.step((0, 0), 400_000), (0.0, 0.0));
        assert_eq!(slow.step((100, 0), 400_001), (0.0, 0.0));
        slow.reset();
        assert_eq!(slow.step((-counts, 0), 500_000), (-1.0, 0.0));
    }
}
