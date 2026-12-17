//! DLSS's history through the game's repeated resets: the game may ask its
//! upscaler to start its history again upscaling after upscaling, each
//! start throwing away what DLSS gathered, which shimmers. A reset is
//! passed on to DLSS unless its upscaling is one of a run of upscalings
//! that each asked for one and each follows the one before: the very next
//! upscaling, of the same textures, sizes, planes and field of view, its
//! jitter the next sample of the game's sequence, and its camera, read from
//! the game's view record as the dispatch was recorded, moved since, but by
//! no more than 3 units and 5 degrees. The first three of a run pass their
//! resets on and DLSS keeps its history from the fourth; an upscaling that
//! asks for no reset, or does not follow, ends the run, so a cut of the
//! camera starts the history again. Without the game's camera, or with a
//! jitter off the sequence, every reset is passed on. Frame generation is
//! given the game's own resets. `RAVANA_DLSS_HISTORY_KEPT=0` passes every
//! reset on.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::graphics::Upscaling;
use ravana_core::switches::{Flag, Rule};

use super::camera::{self, Camera};
use super::record::{COLOUR, DEPTH, MOTION, OUTPUT, Request};

/// Whether DLSS keeps its history through a run of the game's resets:
/// `RAVANA_DLSS_HISTORY_KEPT`, on unless 0.
static KEPT: Flag = Flag::new("RAVANA_DLSS_HISTORY_KEPT", Rule::OnUnlessZero);

/// The upscalings of a run that pass their resets on before DLSS keeps its
/// history.
pub(crate) const WARM_UP: u64 = 3;

/// The farthest a camera moves from one upscaling to the next and still
/// follows, in the game's units.
pub(crate) const MOST_MOVE: f32 = 3.0;

/// The most a camera turns from one upscaling to the next and still
/// follows, in degrees.
pub(crate) const MOST_TURN: f32 = 5.0;

/// How far each axis of the game's jitter moves along its pixel for each
/// sample: the reciprocals of the plastic number and of its square.
const STEPS: [f64; 2] = [0.754_877_666_246_692_7, 0.569_840_290_998_053_2];

/// How far a jitter may lie from a sample of the sequence on each axis and
/// be taken as it, in render pixels; any two samples of a sequence of up to
/// [`MOST_PHASES`] lie more than 0.019 apart on one axis.
const JITTER_SLACK: f64 = 1e-3;

/// The samples of the game's jitter sequence for a render as wide as the
/// output, which a smaller render multiplies by its scale squared.
const NATIVE_PHASES: u64 = 8;

/// The longest jitter sequence searched.
const MOST_PHASES: u32 = 1024;

/// The upscalings DLSS's history keeps track of, one caller at a time.
static HISTORY: Mutex<History> = Mutex::new(History { last: None });

/// Whether the first reset kept was told.
static KEPT_SAID: AtomicBool = AtomicBool::new(false);

/// Resets the history could not tell since the last time asked: without
/// the game's camera, with one not taken against the dispatch, or with a
/// jitter off the sequence.
static UNSEEN: AtomicU64 = AtomicU64::new(0);

/// Whether the history reads the game's camera at each dispatch: while
/// `RAVANA_DLSS_HISTORY_KEPT` is on and the upscaling asked for is DLSS, or
/// the game's own, which DLSS answers on a Series S.
pub fn reads_camera(upscaling: Upscaling) -> bool {
    KEPT.on() && matches!(upscaling, Upscaling::Dlss(_) | Upscaling::Game)
}

/// The game's camera on the calling thread for the history, as a dispatch
/// is recorded: none while the switch is off or nothing reads it.
pub(crate) fn camera() -> Option<Camera> {
    if KEPT.on() { camera::now() } else { None }
}

/// The samples of the game's jitter sequence for a render `render` pixels
/// wide brought to `output`: eight times the square of the scale, cut to a
/// whole number, as FidelityFX counts them; none for an empty render or a
/// sequence of none or past [`MOST_PHASES`].
pub(crate) fn phases(render: u32, output: u32) -> Option<u32> {
    let wide = u64::from(output) * u64::from(output);
    let drawn = u64::from(render) * u64::from(render);
    let count = (NATIVE_PHASES * wide).checked_div(drawn)?;
    u32::try_from(count)
        .ok()
        .filter(|count| (1..=MOST_PHASES).contains(count))
}

/// The jitter of sample `phase` of the game's sequence, in render pixels:
/// on each axis, half a pixel less the fraction of half a pixel and
/// `phase` steps.
pub(crate) fn jitter_at(phase: u32) -> [f64; 2] {
    STEPS.map(|step| 0.5 - (0.5 + f64::from(phase) * step).fract())
}

/// The sample of a sequence of `phases` samples whose jitter `jitter` is,
/// within [`JITTER_SLACK`]; none where it is no sample's.
pub(crate) fn phase_of(jitter: [f32; 2], phases: u32) -> Option<u32> {
    (0..phases).find(|&phase| {
        jitter_at(phase)
            .iter()
            .zip(jitter)
            .all(|(&sample, given)| (sample - f64::from(given)).abs() <= JITTER_SLACK)
    })
}

/// How far `camera` moved from `before`, squared, and how far it turned,
/// as the square of the chord the turn moves a unit axis by: half the sum
/// of its three axes' moves squared.
fn motion(camera: &Camera, before: &Camera) -> (f32, f32) {
    let apart = |row: usize| -> f32 {
        camera.matrix[row][..3]
            .iter()
            .zip(&before.matrix[row][..3])
            .map(|(now, then)| (now - then) * (now - then))
            .sum()
    };
    (apart(3), (apart(0) + apart(1) + apart(2)) / 2.0)
}

/// The square of the chord a turn of [`MOST_TURN`] moves a unit axis by.
fn most_turn_chord() -> f32 {
    let chord = 2.0 * (MOST_TURN / 2.0).to_radians().sin();
    chord * chord
}

/// An upscaling that asked to start its history again, as the history
/// tells whether it follows the one before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    /// The upscaling's number, counting DLSS's upscalings.
    pub(crate) number: u64,
    /// Its colour, depth, motion vectors and output.
    pub(crate) textures: [usize; 4],
    /// The size the scene is drawn at.
    pub(crate) render: [u32; 2],
    /// The size it is brought to.
    pub(crate) output: [u32; 2],
    /// The dispatch's planes and vertical field of view.
    pub(crate) lens: [f32; 3],
    /// The jitter's sample in the game's sequence.
    pub(crate) phase: u32,
    /// The samples in the sequence.
    pub(crate) phases: u32,
    /// The game's camera.
    pub(crate) camera: Camera,
}

impl Sample {
    /// The upscaling `request` asks for, DLSS's upscaling `number`, as the
    /// history sees it: none without the game's camera or with one not
    /// taken against the dispatch, or with a jitter that is no sample of the
    /// game's sequence.
    pub(crate) fn of(number: u64, request: &Request) -> Option<Self> {
        let camera = request.seen?;
        let view = &request.view;
        if !camera::taken(&camera, view) {
            return None;
        }
        let phases = phases(view.render[0], view.output[0])?;
        let phase = phase_of(view.jitter, phases)?;
        Some(Self {
            number,
            textures: [COLOUR, DEPTH, MOTION, OUTPUT].map(|index| request.textures[index].0),
            render: view.render,
            output: view.output,
            lens: [view.near, view.far, view.fov_y],
            phase,
            phases,
            camera,
        })
    }

    /// Whether it follows `before`: the very next upscaling, of the same
    /// textures, sizes, planes and field of view, its jitter the next
    /// sample of the sequence, and its camera of the same planes, field of
    /// view and shape, moved or turned, by no more than [`MOST_MOVE`] units
    /// and [`MOST_TURN`] degrees.
    pub(crate) fn follows(&self, before: &Self) -> bool {
        let lens = |camera: &Camera| {
            [camera.near, camera.far, camera.fov_degrees, camera.aspect].map(f32::to_bits)
        };
        let same = before.number.checked_add(1) == Some(self.number)
            && self.textures == before.textures
            && self.render == before.render
            && self.output == before.output
            && self.lens.map(f32::to_bits) == before.lens.map(f32::to_bits)
            && self.phases == before.phases
            && self.phase == (before.phase + 1) % self.phases
            && lens(&self.camera) == lens(&before.camera);
        let (moved, turned) = motion(&self.camera, &before.camera);
        same && (moved > 0.0 || turned > 0.0)
            && moved <= MOST_MOVE * MOST_MOVE
            && turned <= most_turn_chord()
    }
}

/// The upscalings DLSS's history keeps track of: the last of a run of
/// resets that follow each other, with the run's length.
#[derive(Debug, Default)]
pub(crate) struct History {
    /// The last upscaling of the run and how many it holds.
    last: Option<(Sample, u64)>,
}

impl History {
    /// Whether DLSS starts its history again for an upscaling the game
    /// asked to start it again when `reset`, `sample` the upscaling where
    /// the history can tell it: never without a reset, which ends any run;
    /// with one, unless it follows the last of a run already holding
    /// [`WARM_UP`] upscalings or more; a reset without a sample ends the
    /// run too.
    pub(crate) fn started(&mut self, reset: bool, sample: Option<Sample>) -> bool {
        let Some(sample) = sample.filter(|_| reset) else {
            self.last = None;
            return reset;
        };
        let run = match &self.last {
            Some((before, run)) if sample.follows(before) => run.saturating_add(1),
            _ => 1,
        };
        self.last = Some((sample, run));
        run <= WARM_UP
    }

    /// Forgets the run, as after an upscaling DLSS did not record.
    pub(crate) fn forget(&mut self) {
        self.last = None;
    }
}

/// Whether DLSS starts its history again for upscaling `number` of
/// `request`, which the game asked to start it again when `reset`: as the
/// game asks while `RAVANA_DLSS_HISTORY_KEPT=0`, else as the run of resets
/// says ([`History::started`]), a reset the history cannot tell counted
/// ([`unseen_since`]) and the first reset kept told once.
pub(crate) fn started(reset: bool, number: u64, request: &Request) -> bool {
    if !KEPT.on() {
        return reset;
    }
    let sample = if reset {
        Sample::of(number, request)
    } else {
        None
    };
    if reset && sample.is_none() {
        UNSEEN.fetch_add(1, Ordering::Relaxed);
    }
    let started = HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .started(reset, sample);
    if reset && !started && !KEPT_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", warm_up = WARM_UP, "DLSS keeps its history through the game's repeated resets while each upscaling follows the one before; a cut starts it again");
    }
    started
}

/// Resets the history could not tell since the last time asked, each
/// passed on: without the game's camera, with one not taken against the
/// dispatch, or with a jitter off the sequence.
pub(crate) fn unseen_since() -> u64 {
    UNSEEN.swap(0, Ordering::Relaxed)
}

/// Forgets the run of resets, as after an upscaling DLSS did not record or
/// once the game let go of its upscaler.
pub(crate) fn forget() {
    HISTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .forget();
}

#[cfg(test)]
mod tests;
