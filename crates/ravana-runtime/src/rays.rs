//! Ray tracing off, by the game's own settings: every block of graphics
//! settings reaches the game through its settings manager's apply, and
//! code put at that function's start (`crate::settings`) writes into the
//! block, before the game copies and applies it, its ray-traced sun and
//! local lights' shadows at quality 0, its ray-traced shadows of distant
//! lights and moving objects off, and its ray-tracing structures' and
//! reflections' quality at its lowest level, each by a switch of its own.
//! Its global illumination keeps the game's own quality: at the lowest it
//! places half the screen probes, each lighting twice as much of the
//! picture, and with every ray finding nothing a probe's light swings from
//! frame to frame, soft dark smudges on shaded walls that move while the
//! camera stands still; `RAVANA_RAY_TRACING_OFF_GI=1` lowers it too. Its global illumination
//! and reflections still take their traced paths at any quality, the
//! technique being chosen once at load, and with no structures built those
//! find nothing: Ravana's fill light makes up for them. The block's ray
//! tracing fields are logged before and after the first time. Whatever
//! the mode, a line each second tells the probe lighting's gate, the word
//! its passes test beside it, the startup state, and the structure
//! builder's dispatches and those dropped in the second.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::graphics::RayTracing;
use ravana_core::switches::{Flag, Rule};
use ravana_graphics::draw::drops::{self, Why};
use ravana_graphics::pipeline::builder;
use ravana_sys::patch;
use ravana_title::hooks::{LOWEST_QUALITY, LightGates, RayFields};

/// `RAVANA_RAY_TRACING_OFF_STRUCTURES`, on unless `0`: while ray tracing
/// is off, the structures' quality is set to the game's lowest level too.
static STRUCTURES: Flag = Flag::new("RAVANA_RAY_TRACING_OFF_STRUCTURES", Rule::OnUnlessZero);

/// `RAVANA_RAY_TRACING_OFF_REFLECTIONS`, on unless `0`: while ray tracing
/// is off, the reflections' quality is set to the game's lowest level too.
static REFLECTIONS: Flag = Flag::new("RAVANA_RAY_TRACING_OFF_REFLECTIONS", Rule::OnUnlessZero);

/// `RAVANA_RAY_TRACING_OFF_GI`, `1` only: while ray tracing is off, the
/// global illumination's quality is set to the game's lowest level too.
static ILLUMINATION: Flag = Flag::new("RAVANA_RAY_TRACING_OFF_GI", Rule::OnlyIfOne);

/// Which of the game's ray tracing qualities ray tracing off also sets to
/// the game's lowest level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lowered {
    /// The structures'.
    pub(crate) structures: bool,
    /// The global illumination's.
    pub(crate) illumination: bool,
    /// The reflections'.
    pub(crate) reflections: bool,
}

impl Lowered {
    /// As the switches ask.
    fn asked() -> Self {
        Self {
            structures: STRUCTURES.on(),
            illumination: ILLUMINATION.on(),
            reflections: REFLECTIONS.on(),
        }
    }
}

/// Where a block keeps its ray tracing fields, and which qualities are
/// lowered, set before the apply is taken over.
static FIELDS: OnceLock<(RayFields, Lowered)> = OnceLock::new();

/// Whether a block's fields were logged.
static TOLD: AtomicBool = AtomicBool::new(false);

/// The gates and the image's base, for the line.
static GATES: OnceLock<(LightGates, usize)> = OnceLock::new();

/// The builder's dispatches and those dropped at the last line.
static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The values of `block`'s ray tracing `fields`, in the order of
/// [`RayFields::all`].
fn values(block: &[u8], fields: &RayFields) -> [i64; 7] {
    fields.all().map(|(at, width)| {
        let mut bytes = [0_u8; 4];
        if let (Some(from), Some(to)) = (block.get(at..at + width), bytes.get_mut(..width)) {
            to.copy_from_slice(from);
        }
        if width == 4 {
            i64::from(i32::from_le_bytes(bytes))
        } else {
            i64::from(bytes[0])
        }
    })
}

/// Writes ray tracing off into `block`: the sun and local lights' traced
/// shadows at quality 0 and the distant lights' and moving objects' off,
/// and the qualities `lowered` names at the game's lowest level. The
/// fields' values before and after.
pub(crate) fn switch_off(
    block: &mut [u8],
    fields: &RayFields,
    lowered: Lowered,
) -> ([i64; 7], [i64; 7]) {
    let before = values(block, fields);
    let qualities = [
        (fields.structures, lowered.structures),
        (fields.illumination, lowered.illumination),
        (fields.reflections, lowered.reflections),
    ];
    let set = [(fields.sun_shadows, 0), (fields.local_shadows, 0)]
        .into_iter()
        .chain(
            qualities
                .into_iter()
                .filter(|&(_, lower)| lower)
                .map(|(at, _)| (at, LOWEST_QUALITY)),
        );
    for (at, level) in set {
        if let Some(word) = block.get_mut(at..at + 4) {
            word.copy_from_slice(&i32::to_le_bytes(level));
        }
    }
    for at in [fields.distant_shadows, fields.moving_shadows] {
        if let Some(byte) = block.get_mut(at) {
            *byte = 0;
        }
    }
    (before, values(block, fields))
}

/// Ray tracing off written into `block`, which the game is about to make
/// current, the first time logged.
fn write(block: &mut [u8]) {
    if let Some(&(fields, lowered)) = FIELDS.get() {
        let (before, after) = switch_off(block, &fields, lowered);
        if !TOLD.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "d3d12", ?before, ?after, "ray tracing off: the game's settings block, its traced sun and local shadows' quality, structures', illumination's and reflections' quality, and distant and moving shadows, before and after");
        }
    }
}

/// The word of `width` bytes of the game's at `at`, read through the
/// guarded copy; 0 where it cannot be read.
fn read(at: usize, width: usize) -> u32 {
    let mut bytes = [0_u8; 4];
    let Some(part) = bytes.get_mut(..width) else {
        return 0;
    };
    if !ravana_sys::safe::read(at, part) {
        return 0;
    }
    u32::from_le_bytes(bytes)
}

/// The second's line: the probe lighting's gate, the word beside it, the
/// startup state, and the builder's dispatches and drops in the second's
/// `frames` frames.
fn speak(frames: u64, _long: bool) {
    let Some(&(gates, base)) = GATES.get() else {
        return;
    };
    let now = [builder::dispatches(), drops::dropped(Why::Builder)];
    let [dispatches, dropped] = std::array::from_fn(|index| {
        now[index].saturating_sub(LAST[index].swap(now[index], Ordering::Relaxed))
    });
    tracing::info!(
        target: "d3d12",
        probe_gate = read(base + gates.probes, 1),
        probe_word = read(base + gates.probe_word, 4),
        startup_state = read(base + gates.state, 4),
        frames,
        builder_dispatches = dispatches,
        builder_dropped = dropped,
        "the game's lighting in the last second"
    );
}

/// The line each second for the image at `base`, whose executable hashes
/// to `build`, and with ray tracing off its writer handed to the settings
/// manager's apply (`crate::settings`), the manager's functions checked
/// first; left as it was, and logged, when the build is unknown or a start
/// differs. The panels are told what ray tracing off lowers, nothing where
/// a start differs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(settings) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.settings)
    else {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; its settings stay its own");
        return;
    };
    if GATES.set((settings.gates, base)).is_ok() {
        ravana_graphics::output::meter::add_speaker(speak);
    }
    if ravana_graphics::effective::effective().ray_tracing.runs != RayTracing::Off {
        return;
    }
    if let Some(offset) = settings.verify(base, patch::holds) {
        tracing::warn!(target: "d3d12", function = format_args!("{offset:#x}"), "ray tracing off: a function of the game's settings manager differs from the known build's; its ray tracing settings stay its own");
        ravana_graphics::output::overlay::rays_off(false, false, false);
        return;
    }
    let lowered = Lowered::asked();
    let _ = FIELDS.set((settings.fields, lowered));
    crate::settings::write_also(write);
    ravana_graphics::output::overlay::rays_off(
        lowered.structures,
        lowered.illumination,
        lowered.reflections,
    );
    tracing::info!(
        target: "d3d12",
        structures = lowered.structures,
        illumination = lowered.illumination,
        reflections = lowered.reflections,
        "ray tracing off: the game's settings carry its traced shadows off, and the structures', illumination's and reflections' quality at their lowest where true, into every block it applies"
    );
}

#[cfg(test)]
mod tests;
