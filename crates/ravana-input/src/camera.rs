//! The mouse turning the game's camera itself, one to one: the input
//! thread gathers the mouse's motion as radians of turn, at the
//! sensitivity and the situation's factor, and Ravana's code after the
//! game's own look input adds them, once a frame, to the turn the stick
//! asks for, slowed by the camera's zoom as the stick is. Every camera the
//! game fills in a frame gets the frame's turn; a camera filled again gets
//! what came since. The game counts the player as looking around while
//! the mouse moves, and in a vehicle the camera stays where the mouse put
//! it, its swing back held, for as long as the recentre setting says.
//! While the game's cameras stop asking, the mouse pushes the stick again.
//! A camera whose look the game holds still, as in a minigame, never
//! turns; while the game holds still every camera it fills, or asks for no
//! turn while it reads the pad, the camera counts as held
//! (`RAVANA_CAMERA_LOCK`), and on foot the mouse points the right stick.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::context::Micros;
use crate::layer::Layer;
use crate::motion::Look;
use crate::settings::{Mouse, Recentre};

/// How long after the game last asked for a turn its camera still takes
/// the mouse's motion: longer than a frame at the lowest frame rates and
/// than the game's longest stalls.
const LIVE: Micros = 2_000_000;

/// The least zoom factor the game means; below it, or past
/// [`GREATEST_ZOOM`], a factor counts as 1.
const LEAST_ZOOM: f32 = 0.02;

/// See [`LEAST_ZOOM`].
const GREATEST_ZOOM: f32 = 2.0;

/// The most turn kept waiting each way, in radians: a whole turn.
const MOST: f32 = std::f32::consts::TAU;

/// The cameras one frame's turn goes to at most.
const BLOCKS: usize = 4;

/// How often the turn is reported while the trace is on.
const REPORT: Micros = 1_000_000;

/// How long the game asks for no turn while it reads the pad before its
/// camera counts as held.
const UNASKED: Micros = 250_000;

/// How lately the game must have read the pad for a camera it does not
/// ask about to count as held rather than the game stalled.
const READING: Micros = 100_000;

/// A frame's turn for a camera's look block.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Turn {
    /// Radians of heading, left positive.
    pub heading: f32,
    /// Radians of pitch, up positive.
    pub pitch: f32,
    /// Whether the game is to count the player as looking around.
    pub looking: bool,
    /// Whether the camera's zoom slows the turn.
    pub zoom_slows: bool,
}

impl Turn {
    /// Whether it turns the camera at all.
    #[must_use]
    pub fn turns(self) -> bool {
        self.heading != 0.0 || self.pitch != 0.0
    }

    /// Its heading and pitch with the camera's zoom factors, heading's and
    /// pitch's: each a factor the game means slows its axis while the zoom
    /// slows the turn; any other counts as 1.
    #[must_use]
    pub fn zoomed(self, (heading, pitch): (f32, f32)) -> (f32, f32) {
        let factor = |value: f32| {
            if self.zoom_slows && value.is_finite() && (LEAST_ZOOM..=GREATEST_ZOOM).contains(&value)
            {
                value
            } else {
                1.0
            }
        };
        (self.heading * factor(heading), self.pitch * factor(pitch))
    }
}

/// How long the game counts the player as looking around after the mouse
/// last moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// In the frames it moved in, as with the stick.
    Moving,
    /// Until this long after it last moved.
    For(Micros),
    /// For as long as the situation lasts.
    Always,
}

impl Hold {
    /// The hold `mouse` asks for on the base layer `layer`: the recentre
    /// setting in any seat of a vehicle, the stick's way elsewhere.
    fn of(mouse: &Mouse, layer: Layer) -> Self {
        let seated = matches!(
            layer,
            Layer::Driving | Layer::Bicycle | Layer::Aircraft | Layer::Passenger
        );
        match mouse.recentre {
            Recentre::Never if seated => Self::Always,
            Recentre::AfterIdle if seated => Self::For(micros(mouse.recentre_after)),
            _ => Self::Moving,
        }
    }
}

/// The turn handed out in one frame, for every camera filled in it.
#[derive(Debug, Clone, Copy, Default)]
struct Latch {
    /// The game's frame, when it could be read.
    frame: Option<u32>,
    /// The look blocks given it, by address.
    blocks: [usize; BLOCKS],
    /// How many of `blocks` are given.
    given: usize,
    /// The turn.
    turn: Turn,
}

/// Whether the game holds its cameras' look still, frame by frame: every
/// block it fills in a whole frame held still holds the camera, and a block
/// it turns lets it go at once.
#[derive(Debug, Clone, Copy, Default)]
struct Stillness {
    /// The frame being filled, when it could be read.
    frame: Option<u32>,
    /// Whether every block filled in that frame so far was held still.
    all: bool,
    /// Whether the camera is held.
    held: bool,
}

impl Stillness {
    /// Notes a block filled in `frame`, held `still` or not: whether the
    /// camera is held now. Without the frame, each block starts a frame.
    const fn note(&mut self, frame: Option<u32>, still: bool) -> bool {
        let new = match (frame, self.frame) {
            (Some(frame), Some(before)) => frame != before,
            _ => true,
        };
        if new {
            self.held = self.all;
            self.frame = frame;
            self.all = true;
        }
        self.all &= still;
        self.held &= still;
        self.held
    }
}

/// The turn reported each second while the trace is on.
#[derive(Debug, Clone, Copy, Default)]
struct Report {
    /// Counts of motion gathered, right and down.
    counts: (i64, i64),
    /// Frames the game took a turn in.
    frames: u32,
    /// Frames the player counted as looking around.
    looking: u32,
    /// Radians the cameras turned, heading and pitch, after the zoom.
    turned: (f32, f32),
}

/// What the input thread and the game's cameras share.
#[derive(Debug)]
struct Shared {
    /// Turn gathered and not yet taken: heading, left positive, and pitch,
    /// up positive, in radians.
    pending: (f32, f32),
    /// Whether the mouse moved since the last turn was taken.
    moved: bool,
    /// When the mouse last moved.
    moved_at: Option<Micros>,
    /// How long the game counts the player as looking around.
    hold: Hold,
    /// Whether the camera's zoom slows the turn.
    zoom_slows: bool,
    /// The frame's turn as handed out.
    latch: Latch,
    /// When the game last asked for a turn.
    asked_at: Option<Micros>,
    /// Whether the camera took the mouse's motion when last looked at.
    taking: bool,
    /// Whether the game holds its cameras' look still.
    stillness: Stillness,
    /// The turn since the last report.
    report: Report,
    /// When the turn was last reported.
    reported_at: Micros,
}

/// Whether the game's look input has Ravana's code after it.
static HOOKED: AtomicBool = AtomicBool::new(false);

/// The shared state.
static SHARED: Mutex<Shared> = Mutex::new(Shared {
    pending: (0.0, 0.0),
    moved: false,
    moved_at: None,
    hold: Hold::Moving,
    zoom_slows: true,
    latch: Latch {
        frame: None,
        blocks: [0; BLOCKS],
        given: 0,
        turn: Turn {
            heading: 0.0,
            pitch: 0.0,
            looking: false,
            zoom_slows: true,
        },
    },
    asked_at: None,
    taking: false,
    stillness: Stillness {
        frame: None,
        all: false,
        held: false,
    },
    report: Report {
        counts: (0, 0),
        frames: 0,
        looking: 0,
        turned: (0.0, 0.0),
    },
    reported_at: 0,
});

/// The shared state, locked.
fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `seconds` as microseconds, none below 0.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a setting of at most 30 seconds"
)]
fn micros(seconds: f32) -> Micros {
    (seconds.max(0.0) * 1_000_000.0) as Micros
}

/// A count of motion as a float.
#[expect(clippy::cast_precision_loss, reason = "counts of one step")]
fn counts_f32(counts: i32) -> f32 {
    counts as f32
}

impl Shared {
    /// Adds the motion `(dx, dy)`, right and down, at `now`, as `look`
    /// turns, with the hold and zoom `mouse` asks for on `layer`.
    fn feed(
        &mut self,
        (dx, dy): (i32, i32),
        look: Look,
        (layer, mouse): (Layer, &Mouse),
        now: Micros,
    ) {
        let radians = look.radians_per_count();
        let (right, up) = look.upright((counts_f32(dx), counts_f32(dy)));
        self.pending.0 = (self.pending.0 - right * radians).clamp(-MOST, MOST);
        self.pending.1 = (self.pending.1 + up * radians).clamp(-MOST, MOST);
        if (dx, dy) != (0, 0) {
            self.moved = true;
            self.moved_at = Some(now);
            self.report.counts.0 += i64::from(dx);
            self.report.counts.1 += i64::from(dy);
        }
        self.hold = Hold::of(mouse, layer);
        self.zoom_slows = mouse.zoom_slows;
    }

    /// Drops the turn gathered: the situation no longer looks.
    fn clear(&mut self) {
        self.pending = (0.0, 0.0);
        self.moved = false;
        self.hold = Hold::Moving;
    }

    /// Whether the hold keeps the player looking around at `now`, the mouse
    /// still or not: for ever, until the wait after it last moved, or not
    /// past its motion.
    fn held(&self, now: Micros) -> bool {
        match self.hold {
            Hold::Moving => false,
            Hold::For(span) => self
                .moved_at
                .is_some_and(|at| now.saturating_sub(at) < span),
            Hold::Always => true,
        }
    }

    /// The turn gathered, taken at `now`, with whether the player counts as
    /// looking around.
    fn drain(&mut self, now: Micros) -> Turn {
        let turn = Turn {
            heading: self.pending.0,
            pitch: self.pending.1,
            looking: self.moved || self.held(now),
            zoom_slows: self.zoom_slows,
        };
        self.pending = (0.0, 0.0);
        self.moved = false;
        turn
    }

    /// The turn for the look block at `block`, filled in the game's frame
    /// `frame` at `now`, its look held `still` or not: none while held
    /// still, the turn gathered dropped once every camera is; the frame's
    /// turn when another camera took it this frame, else what came since
    /// the last.
    fn take(&mut self, block: usize, frame: Option<u32>, still: bool, now: Micros) -> Turn {
        self.asked_at = Some(now);
        let held = self.stillness.note(frame, still);
        if still {
            if held {
                self.pending = (0.0, 0.0);
                self.moved = false;
            }
            return Turn::default();
        }
        let latch = &mut self.latch;
        let given = latch.blocks.get(..latch.given).unwrap_or(&[]);
        if latch.given > 0
            && latch.frame == frame
            && latch.given < BLOCKS
            && !given.contains(&block)
        {
            latch.blocks[latch.given] = block;
            latch.given += 1;
            return latch.turn;
        }
        let turn = self.drain(now);
        self.latch = Latch {
            frame,
            blocks: [block, 0, 0, 0],
            given: 1,
            turn,
        };
        if turn.turns() {
            self.report.frames += 1;
        }
        if turn.looking {
            self.report.looking += 1;
        }
        turn
    }

    /// Whether the recentre setting holds a vehicle's camera where the mouse
    /// put it at `now`, the look input `hooked` or not: while the camera
    /// takes the motion, for ever when it never recentres, until the wait
    /// after the mouse last moved when it does after one, never when the
    /// game decides.
    fn holds(&self, hooked: bool, now: Micros) -> bool {
        self.takes(hooked, now) && self.held(now)
    }

    /// Whether the game holds its camera at `now`, the look input `hooked`
    /// or not and the game having last read the pad at `read`: it held
    /// still every camera it filled in its last whole frame and none since,
    /// or it asked before and has asked for no turn for [`UNASKED`] while
    /// it read the pad in the last [`READING`], as the game runs then and
    /// does not stall.
    fn held_still(&self, hooked: bool, now: Micros, read: Micros) -> bool {
        let Some(asked) = self.asked_at.filter(|_| hooked) else {
            return false;
        };
        let unasked = now.saturating_sub(asked) >= UNASKED
            && now.saturating_sub(read) <= READING
            && read > asked;
        self.stillness.held || unasked
    }

    /// Whether the game's camera takes the mouse's motion at `now`, the
    /// look input `hooked` or not.
    fn takes(&self, hooked: bool, now: Micros) -> bool {
        hooked
            && self
                .asked_at
                .is_some_and(|at| now.saturating_sub(at) <= LIVE)
    }
}

/// Has the input system know the game's look input has Ravana's code after
/// it: from then on the camera takes the mouse's motion whenever the game
/// asks for a turn.
pub fn hooked() {
    HOOKED.store(true, Ordering::Release);
}

/// Whether the game's camera takes the mouse's motion at `now`: its look
/// input has Ravana's code after it, and a camera asked for a turn in the
/// last two seconds. The change either way is logged.
pub(crate) fn takes(now: Micros) -> bool {
    let mut shared = shared();
    let taking = shared.takes(HOOKED.load(Ordering::Acquire), now);
    let changed = taking != shared.taking;
    shared.taking = taking;
    drop(shared);
    if changed && taking {
        tracing::info!(target: "input", "the game's camera takes the mouse's motion, one to one");
    } else if changed {
        tracing::info!(target: "input", "the game's camera stopped asking for a turn; the mouse pushes the stick");
    }
    taking
}

/// Whether a camera the game holds still never turns and the mouse points
/// the right stick on foot while the game holds every camera,
/// `RAVANA_CAMERA_LOCK`, on unless 0.
fn camera_lock() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_CAMERA_LOCK").is_none_or(|value| value != "0"))
}

/// Whether the game holds its camera at `now`, as in a minigame: it held
/// still every camera it filled in its last whole frame, or it has asked
/// for no turn for a quarter of a second while it reads the pad; never
/// before its look input has Ravana's code after it, nor with
/// `RAVANA_CAMERA_LOCK=0`.
pub(crate) fn held(now: Micros) -> bool {
    camera_lock()
        && shared().held_still(
            HOOKED.load(Ordering::Acquire),
            now,
            crate::gameinput::delivery().at,
        )
}

/// Adds the motion `(dx, dy)`, right and down, at `now`, as `look` turns,
/// with the hold and zoom `mouse` asks for on the base layer `layer`.
pub(crate) fn feed(motion: (i32, i32), look: Look, situation: (Layer, &Mouse), now: Micros) {
    shared().feed(motion, look, situation, now);
}

/// Drops the turn gathered: the situation no longer looks.
pub(crate) fn clear() {
    shared().clear();
}

/// The turn for the camera whose look block is at `block`, filled in the
/// game's frame `frame`, its look held `still` by the game or not, which
/// counts only while `RAVANA_CAMERA_LOCK` is on: called by Ravana's code
/// after the game's look input, on the game's thread.
pub fn take(block: usize, frame: Option<u32>, still: bool) -> Turn {
    shared().take(
        block,
        frame,
        still && camera_lock(),
        crate::gameinput::now(),
    )
}

/// Whether a vehicle's camera is to stay where the mouse put it now, its
/// swing back held: called by Ravana's code in place of the swing back, on
/// the game's thread.
pub fn holds() -> bool {
    shared().holds(HOOKED.load(Ordering::Acquire), crate::gameinput::now())
}

/// Notes the turn a camera was given, `heading` and `pitch` in radians
/// after its zoom, for the trace.
pub fn turned(heading: f32, pitch: f32) {
    let mut shared = shared();
    shared.report.turned.0 += heading;
    shared.report.turned.1 += pitch;
}

/// Logs the turn of the last second at `now`, when `trace` is on and the
/// cameras took any.
pub(crate) fn report(now: Micros, trace: bool) {
    let mut shared = shared();
    if now.saturating_sub(shared.reported_at) < REPORT {
        return;
    }
    shared.reported_at = now;
    let report = std::mem::take(&mut shared.report);
    drop(shared);
    if !trace || (report.frames == 0 && report.looking == 0) {
        return;
    }
    tracing::info!(
        target: "input",
        frames = report.frames,
        looking = report.looking,
        counts = format_args!("{},{}", report.counts.0, report.counts.1),
        heading_degrees = format_args!("{:.2}", report.turned.0.to_degrees()),
        pitch_degrees = format_args!("{:.2}", report.turned.1.to_degrees()),
        "the mouse turned the camera, a second"
    );
}

#[cfg(test)]
mod tests {
    use super::{Hold, LIVE, Shared, Turn, clear, feed, held, hooked, report, take, takes, turned};
    use crate::layer::Layer;
    use crate::motion::Look;
    use crate::settings::{Mouse, Recentre};

    /// A fresh shared state.
    fn fresh() -> Shared {
        Shared {
            pending: (0.0, 0.0),
            moved: false,
            moved_at: None,
            hold: Hold::Moving,
            zoom_slows: true,
            latch: super::Latch::default(),
            asked_at: None,
            taking: false,
            stillness: super::Stillness::default(),
            report: super::Report::default(),
            reported_at: 0,
        }
    }

    /// The look at the default settings on foot.
    fn on_foot() -> (Look, Mouse) {
        let mouse = Mouse::default();
        (Look::new(&mouse, Layer::OnFoot, false), mouse)
    }

    /// A count turns 0.088 degrees at the default sensitivity: right turns
    /// the heading down, up raises the pitch, and up is down inverted.
    #[test]
    fn counts_turn_as_the_sensitivity_says() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        shared.feed((100, -50), look, (Layer::OnFoot, &mouse), 1_000);
        let turn = shared.take(0x1000, Some(7), false, 2_000);
        assert!(
            (turn.heading + (8.8_f32).to_radians()).abs() < 1e-6,
            "{turn:?}"
        );
        assert!(
            (turn.pitch - (4.4_f32).to_radians()).abs() < 1e-6,
            "{turn:?}"
        );
        assert!(turn.looking && turn.zoom_slows);
        let inverted = Look {
            invert_y: true,
            ..look
        };
        shared.feed((0, -50), inverted, (Layer::OnFoot, &mouse), 3_000);
        let turn = shared.take(0x1000, Some(8), false, 4_000);
        assert!(
            (turn.pitch + (4.4_f32).to_radians()).abs() < 1e-6,
            "{turn:?}"
        );
    }

    /// Every camera filled in a frame gets the frame's turn; one filled
    /// again gets what came since, and the next frame what came after.
    #[test]
    fn a_frame_turns_every_camera_once() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        shared.feed((10, 0), look, (Layer::OnFoot, &mouse), 1_000);
        let first = shared.take(0x1000, Some(5), false, 2_000);
        let second = shared.take(0x2000, Some(5), false, 2_100);
        assert!(first.turns() && first == second, "{first:?} {second:?}");
        let again = shared.take(0x1000, Some(5), false, 2_200);
        assert!(!again.turns(), "{again:?}");
        shared.feed((20, 0), look, (Layer::OnFoot, &mouse), 3_000);
        let next = shared.take(0x2000, Some(6), false, 4_000);
        assert!(
            (next.heading - 2.0 * first.heading).abs() < 1e-6,
            "{next:?}"
        );
        let other = shared.take(0x1000, Some(6), false, 4_100);
        assert_eq!(other, next);
    }

    /// Without the game's frame, a camera filled again starts the next
    /// frame's turn, so a paused game's cameras never turn twice.
    #[test]
    fn without_frames_a_camera_takes_once() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        shared.feed((10, 0), look, (Layer::OnFoot, &mouse), 1_000);
        assert!(shared.take(0x1000, None, false, 2_000).turns());
        assert!(!shared.take(0x1000, None, false, 2_100).turns());
        assert!(!shared.take(0x1000, None, false, 2_200).turns());
    }

    /// In a vehicle the player counts as looking around while the mouse
    /// moves and for the recentre's wait after, always when it never
    /// recentres, and only while it moves when it always does; on foot only
    /// while it moves.
    #[test]
    fn the_recentre_setting_holds_a_vehicles_camera() {
        let wait = |recentre, layer, after: u64| {
            let mouse = Mouse {
                recentre,
                recentre_after: 1.5,
                ..Mouse::default()
            };
            let look = Look::new(&mouse, layer, false);
            let mut shared = fresh();
            shared.feed((5, 0), look, (layer, &mouse), 1_000_000);
            let moving = shared.take(0x1000, Some(1), false, 1_010_000).looking;
            shared.feed((0, 0), look, (layer, &mouse), 1_000_000 + after);
            let still = shared
                .take(0x1000, Some(2), false, 1_000_000 + after)
                .looking;
            (moving, still)
        };
        assert_eq!(
            wait(Recentre::AfterIdle, Layer::Driving, 1_000_000),
            (true, true)
        );
        assert_eq!(
            wait(Recentre::AfterIdle, Layer::Driving, 2_000_000),
            (true, false)
        );
        assert_eq!(
            wait(Recentre::Never, Layer::Passenger, 60_000_000),
            (true, true)
        );
        assert_eq!(
            wait(Recentre::Always, Layer::Driving, 100_000),
            (true, false)
        );
        assert_eq!(wait(Recentre::Never, Layer::OnFoot, 100_000), (true, false));
        assert_eq!(
            wait(Recentre::AfterIdle, Layer::Aircraft, 1_400_000),
            (true, true)
        );
    }

    /// The zoom slows each axis by a factor the game means, only while the
    /// setting says so; a factor it does not mean counts as 1.
    #[test]
    fn the_zoom_slows_the_turn() {
        let turn = Turn {
            heading: 1.0,
            pitch: -2.0,
            looking: true,
            zoom_slows: true,
        };
        assert_eq!(turn.zoomed((0.5, 0.25)), (0.5, -0.5));
        assert_eq!(turn.zoomed((0.0, f32::NAN)), (1.0, -2.0));
        assert_eq!(turn.zoomed((5.0, 2.0)), (1.0, -4.0));
        let steady = Turn {
            zoom_slows: false,
            ..turn
        };
        assert_eq!(steady.zoomed((0.5, 0.25)), (1.0, -2.0));
    }

    /// A vehicle's camera is held while the mouse moves and the wait after
    /// when it recentres after one, for ever when it never does, never when
    /// the game decides or on foot, and only while the camera takes the
    /// motion.
    #[test]
    fn the_recentre_setting_holds_the_swing_back() {
        let held = |recentre, layer, after: u64| {
            let mouse = Mouse {
                recentre,
                recentre_after: 1.5,
                ..Mouse::default()
            };
            let look = Look::new(&mouse, layer, false);
            let mut shared = fresh();
            shared.take(0x1000, Some(1), false, 1_000_000);
            shared.feed((5, 0), look, (layer, &mouse), 1_000_000);
            shared.holds(true, 1_000_000 + after)
        };
        assert!(held(Recentre::AfterIdle, Layer::Driving, 1_000_000));
        assert!(!held(Recentre::AfterIdle, Layer::Driving, 1_600_000));
        assert!(held(Recentre::Never, Layer::Aircraft, 1_900_000));
        assert!(!held(Recentre::Always, Layer::Driving, 0));
        assert!(!held(Recentre::Never, Layer::OnFoot, 0));
        assert!(!held(Recentre::Never, Layer::Driving, 2_500_000));
        let mouse = Mouse {
            recentre: Recentre::Never,
            ..Mouse::default()
        };
        let mut shared = fresh();
        shared.take(0x1000, Some(1), false, 1_000);
        shared.feed(
            (0, 0),
            Look::new(&mouse, Layer::Driving, false),
            (Layer::Driving, &mouse),
            1_000,
        );
        assert!(shared.holds(true, 2_000) && !shared.holds(false, 2_000));
        shared.clear();
        assert!(!shared.holds(true, 3_000));
    }

    /// The camera takes the motion only once hooked and while it asked in
    /// the last two seconds; clearing drops what was gathered.
    #[test]
    fn the_camera_takes_while_it_asks() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        assert!(!shared.takes(true, 1_000));
        shared.take(0x1000, Some(1), false, 1_000);
        assert!(shared.takes(true, 1_000 + LIVE));
        assert!(!shared.takes(false, 1_000));
        assert!(!shared.takes(true, 2_000 + LIVE));
        shared.feed((100, 0), look, (Layer::OnFoot, &mouse), 3_000);
        shared.clear();
        assert!(!shared.take(0x1000, Some(2), false, 4_000).turns());
    }

    /// Through the shared state, once hooked: a camera asking makes the
    /// camera take the motion, the motion fed reaches the next camera to
    /// ask, a clear drops it, a camera turned is not held, and the second's
    /// report goes out.
    #[test]
    fn a_turn_goes_from_the_input_thread_to_the_camera() {
        let (look, mouse) = on_foot();
        hooked();
        assert!(!takes(crate::gameinput::now()));
        assert!(!take(0x1000, Some(1), false).turns());
        let now = crate::gameinput::now();
        assert!(takes(now));
        feed((10, -5), look, (Layer::OnFoot, &mouse), now);
        let turn = take(0x1000, Some(2), false);
        assert!(turn.turns() && turn.looking && turn.heading < 0.0 && turn.pitch > 0.0);
        turned(turn.heading, turn.pitch);
        feed((10, 0), look, (Layer::OnFoot, &mouse), now);
        clear();
        assert!(!take(0x1000, Some(3), false).turns());
        assert!(
            !held(crate::gameinput::now()),
            "a camera the game turns is not held"
        );
        report(now + 2 * super::REPORT, true);
    }

    /// A camera the game holds still gets no turn; once every camera it
    /// fills in a whole frame is held still the camera is held and the turn
    /// gathered is dropped, and a camera it turns lets it go at once and
    /// takes what came since.
    #[test]
    fn a_camera_held_still_never_turns() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        shared.feed((100, 0), look, (Layer::OnFoot, &mouse), 1_000);
        assert!(!shared.take(0x1000, Some(1), true, 2_000).turns());
        assert!(!shared.take(0x2000, Some(1), true, 2_100).turns());
        assert!(
            !shared.held_still(true, 2_100, 2_000),
            "a frame not yet whole"
        );
        assert!(!shared.take(0x1000, Some(2), true, 3_000).turns());
        assert!(shared.held_still(true, 3_000, 2_900));
        assert!(
            !shared.held_still(false, 3_000, 2_900),
            "the look input not hooked"
        );
        shared.feed((10, 0), look, (Layer::OnFoot, &mouse), 3_050);
        let turn = shared.take(0x2000, Some(2), false, 3_100);
        assert!(turn.turns(), "{turn:?}");
        assert!(
            (turn.heading + (0.88_f32).to_radians()).abs() < 1e-6,
            "only what came after the hold: {turn:?}"
        );
        assert!(!shared.held_still(true, 3_100, 3_000));
    }

    /// Without the game's frame each camera starts a frame: the camera is
    /// held from the second camera held still in a row.
    #[test]
    fn without_frames_each_camera_is_a_frame() {
        let mut shared = fresh();
        shared.take(0x1000, None, true, 1_000);
        assert!(!shared.held_still(true, 1_000, 900));
        shared.take(0x1000, None, true, 2_000);
        assert!(shared.held_still(true, 2_000, 1_900));
        shared.take(0x1000, None, false, 3_000);
        assert!(!shared.held_still(true, 3_000, 2_900));
    }

    /// The camera counts as held once the game has asked for no turn for a
    /// quarter of a second while it reads the pad; not while it stalls,
    /// reading nothing since it last asked or nothing lately, nor before it
    /// ever asked, nor unhooked.
    #[test]
    fn an_unasked_camera_is_held_while_the_game_runs() {
        use super::{READING, UNASKED};
        let mut shared = fresh();
        assert!(!shared.held_still(true, 1_000_000, 999_000), "never asked");
        shared.take(0x1000, Some(1), false, 1_000_000);
        let later = 1_000_000 + UNASKED;
        assert!(!shared.held_still(true, later - 1, later - 2));
        assert!(shared.held_still(true, later, later - 1));
        assert!(!shared.held_still(true, later, 1_000_000), "stalled");
        assert!(
            !shared.held_still(true, later + READING + 1, later),
            "the pad unread lately"
        );
        assert!(!shared.held_still(false, later, later - 1));
    }

    /// The turn waiting never passes a whole turn each way.
    #[test]
    fn the_turn_waiting_is_bounded() {
        let (look, mouse) = on_foot();
        let mut shared = fresh();
        for _ in 0..100 {
            shared.feed((10_000, 0), look, (Layer::OnFoot, &mouse), 1_000);
        }
        let turn = shared.take(0x1000, Some(1), false, 2_000);
        assert!(
            (turn.heading + std::f32::consts::TAU).abs() < 1e-5,
            "{turn:?}"
        );
    }
}
