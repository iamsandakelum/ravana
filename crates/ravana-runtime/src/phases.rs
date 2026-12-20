//! The game's render phases made with the pipelines queued built: the game
//! makes its render phases once, after the start press, their makers
//! creating its second batch of pipelines, and then waits for its own
//! pipeline work. Unless `RAVANA_PHASES_HOLD=0` code put after that function
//! waits too, on the same thread, until no pipeline is queued for building,
//! at most `RAVANA_PHASES_HOLD_S` seconds (300 unless set), so the world
//! starts with the pipelines earlier play asked for built and its first
//! frames wait for none or drop none. The loading screen keeps showing
//! meanwhile, and the game's hang watchdog is quiet (`crate::watchdog`).
//! With the book of created pipelines kept, the making is followed even
//! without the hold, and the book is marked whole once it returns, as it
//! then holds the second batch too. After it a line says how many
//! pipelines the library gave and how many the driver built while the game
//! loaded, from the run's start to the first making's end and from each
//! later making's start to its end, with why the library did not hold
//! them, a few named: none once the warm built what the load asks for.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ravana_core::switches::{Flag, Number, Rule};
use ravana_graphics::pipeline::{book, build_queue, missed};
use ravana_sys::patch::{self, detour};

/// `RAVANA_PHASES_HOLD`, on unless 0: the render phases' making waits for
/// the pipelines queued.
static PHASES_HOLD: Flag = Flag::new("RAVANA_PHASES_HOLD", Rule::OnUnlessZero);

/// `RAVANA_PHASES_HOLD_S`: the longest the hold lasts, in seconds.
static HOLD_S: Number = Number::new("RAVANA_PHASES_HOLD_S");

/// The longest the hold lasts by default, in seconds.
const HOLD_DEFAULT_S: u64 = 300;

/// The render phases' making as it was.
static MAKE: AtomicUsize = AtomicUsize::new(0);

/// The longest the hold lasts.
fn longest() -> Duration {
    Duration::from_secs(
        HOLD_S
            .get()
            .and_then(|seconds| u64::try_from(seconds).ok())
            .unwrap_or(HOLD_DEFAULT_S),
    )
}

/// In the place of the render phases' making: the function as it was,
/// the book told, the pipelines it created and those started at their
/// creation counted, then, with the hold on, the hold until the pipelines
/// queued are built, logged; last, what the driver built while the game
/// loaded, [`tell_built`].
extern "system" fn making() -> u64 {
    let at = MAKE.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, extern "system" fn() -> u64>(at) };
    let (created, started) = build_queue::creations();
    missed::open();
    let result = original();
    book::phases_made();
    let (created_now, started_now) = build_queue::creations();
    if !PHASES_HOLD.on() {
        tracing::info!(
            target: "pipelines",
            created = created_now.saturating_sub(created),
            "the game's render phases are made"
        );
        tell_built();
        return result;
    }
    let hold = build_queue::hold_until_built(longest());
    tracing::info!(
        target: "pipelines",
        created = created_now.saturating_sub(created),
        started_at_creation = started_now.saturating_sub(started),
        queued = hold.queued,
        made = hold.made,
        ms = u64::try_from(hold.waited.as_millis()).unwrap_or(u64::MAX),
        left = hold.left,
        "the game's render phases are made; it was held until the pipelines queued were built (RAVANA_PHASES_HOLD)"
    );
    tell_built();
    result
}

/// Says what the pipeline builds came to from the run's start, or from
/// this making's, to now: the pipelines the library gave, those the driver
/// built as the library did not hold them, how many of those for each
/// reason, and the first few named with why ([`missed`]).
fn tell_built() {
    let taken = missed::take();
    tracing::info!(
        target: "pipelines",
        built = taken.built,
        loaded = taken.loaded,
        why = %taken.reasons_text(),
        named = %taken.named_text(),
        "pipelines the driver built while the game loaded, missing from the pipeline library, and why; a few named"
    );
}

/// Takes over the render phases' making in the image at `base`, whose
/// executable hashes to `build`, unless `RAVANA_PHASES_HOLD=0` and the book
/// is not kept, its start checked first, and has the pipeline builds noted
/// from then on for the line after the first making; left as it was, and
/// logged, when the build is unknown or the start differs. Called before
/// the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !PHASES_HOLD.on() && !book::kept() {
        return;
    }
    let Some(phases) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.render_phases)
    else {
        tracing::info!(target: "pipelines", "this build is unknown to Ravana; its render phases' making is not held");
        return;
    };
    if let Some(offset) = phases.verify(base, patch::holds) {
        tracing::warn!(target: "pipelines", function = format_args!("{offset:#x}"), "the game's render phases' making differs from the known build's; it is not held");
        return;
    }
    let site = phases.make;
    let hook = making as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &MAKE) } {
        Ok(()) => {
            missed::open();
            if PHASES_HOLD.on() {
                tracing::info!(target: "pipelines", seconds = longest().as_secs(), "the game's render phases' making waits for the pipelines queued (RAVANA_PHASES_HOLD)");
            } else {
                tracing::info!(target: "pipelines", "the game's render phases' making is followed for the book");
            }
        }
        Err(error) => {
            tracing::warn!(target: "pipelines", %error, "the game's render phases' making could not be taken over; it is not held");
        }
    }
}
