//! Ray tracing off, by the game's own settings: every block of graphics
//! settings reaches the game through its settings manager's apply, and
//! code put at that function's start writes into the block, before the
//! game copies and applies it, its ray-traced sun and local lights'
//! shadows at quality 0, its ray-traced shadows of distant lights and
//! moving objects off, and its ray-tracing structures', global
//! illumination's and reflections' quality at its lowest level. Its global
//! illumination and reflections still take their traced paths at any
//! quality, the technique being chosen once at load, and with no
//! structures built those find nothing: Ravana's fill light makes up for
//! them. `RAVANA_RAY_TRACING_OFF_DEEP=0` turns off the shadows alone.
//! The block's ray tracing fields are logged before and after the first
//! time. Whatever the mode, a line each second tells the probe lighting's
//! gate, the word its passes test beside it, the startup state, and the
//! structure builder's dispatches and those dropped in the second.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use ravana_core::graphics::RayTracing;
use ravana_core::switches::{Flag, Rule};
use ravana_graphics::draw::drops::{self, Why};
use ravana_graphics::pipeline::builder;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{BLOCK_SIZE, LOWEST_QUALITY, LightGates, RayFields};

/// `RAVANA_RAY_TRACING_OFF_DEEP`, on unless `0`: while ray tracing is
/// off, the structures', global illumination's and reflections' quality
/// are set to the game's lowest level too, as well as its traced shadows.
static DEEP: Flag = Flag::new("RAVANA_RAY_TRACING_OFF_DEEP", Rule::OnUnlessZero);

/// The settings manager's apply as it was.
static APPLY: AtomicUsize = AtomicUsize::new(0);

/// Where a block keeps its ray tracing fields, and whether the deep
/// variant was asked, set before the apply is taken over.
static FIELDS: OnceLock<(RayFields, bool)> = OnceLock::new();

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
/// and when `deep` the structures', global illumination's and reflections'
/// quality at the game's lowest level. The fields' values before and
/// after.
pub(crate) fn switch_off(block: &mut [u8], fields: &RayFields, deep: bool) -> ([i64; 7], [i64; 7]) {
    let before = values(block, fields);
    let deep_fields = [fields.structures, fields.illumination, fields.reflections];
    let lowered = [(fields.sun_shadows, 0), (fields.local_shadows, 0)]
        .into_iter()
        .chain(
            deep_fields
                .map(|at| (at, LOWEST_QUALITY))
                .into_iter()
                .filter(|_| deep),
        );
    for (at, level) in lowered {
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

/// In the place of the settings manager's `apply(manager, block, flag)`:
/// ray tracing off written into the block the game is about to make
/// current, then the function as it was.
///
/// # Safety
///
/// `block` is the game's settings block of [`BLOCK_SIZE`] bytes, writable
/// and read whole by the function on this thread.
unsafe extern "system" fn apply(manager: usize, block: usize, flag: u32) -> u64 {
    if let Some(&(fields, deep)) = FIELDS.get()
        && block != 0
    {
        let bytes = std::ptr::with_exposed_provenance_mut::<u8>(block);
        let contents = unsafe { std::slice::from_raw_parts_mut(bytes, BLOCK_SIZE) };
        let (before, after) = switch_off(contents, &fields, deep);
        if !TOLD.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "d3d12", deep, ?before, ?after, "ray tracing off: the game's settings block, its traced sun and local shadows' quality, structures', illumination's and reflections' quality, and distant and moving shadows, before and after");
        }
    }
    let original = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize, u32) -> u64>(
            APPLY.load(Ordering::Acquire),
        )
    };
    unsafe { original(manager, block, flag) }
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
/// to `build`, and with ray tracing off its settings manager's apply taken
/// over, its functions checked first; left as it was, and logged, when the
/// build is unknown or a start differs.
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
        return;
    }
    let deep = DEEP.on();
    let _ = FIELDS.set((settings.fields, deep));
    let site = settings.apply;
    let hook = apply as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &APPLY) } {
        Ok(()) => {
            tracing::info!(target: "d3d12", deep, "ray tracing off: the game's settings carry its traced shadows off, and when deep its structures, global illumination and reflections at their lowest, into every block it applies");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "ray tracing off: the game's settings apply could not be taken over; its ray tracing settings stay its own");
        }
    }
}

#[cfg(test)]
mod tests;
