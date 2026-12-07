//! The game's compute graph of small tensor operations, recorded in render
//! phase 36 at 300 to 1,400 tiny dispatches a frame, held back for
//! measured comparisons with `RAVANA_ML_GRAPH`: `skip` records none of the
//! jobs queued for it, `half` only those of one of its two job lists, which
//! change places each frame, so every other frame's. Code put in the place
//! of the runner's test of whether to record a queued job answers no for
//! those, so the runner's queue wait and signal around the jobs still pair;
//! the game empties each list when the two change places, recorded or not,
//! and the models that queued the jobs read what their jobs last wrote. Two
//! of the game's systems run the models, per entity; what reads their
//! results is not known, so the picture may change, which is why this is
//! for measuring only.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::Text;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::GRAPH_LIST_BYTES;

/// `RAVANA_ML_GRAPH`: `skip` or `half`; anything else leaves the graph as
/// the game has it.
static ML_GRAPH: Text = Text::new("RAVANA_ML_GRAPH");

/// The runner's test as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The address of the job lists, set before the test is taken over.
static LISTS: AtomicUsize = AtomicUsize::new(0);

/// The jobs held back since the last line, each time the runner asked.
static HELD: AtomicU64 = AtomicU64::new(0);

/// The jobs the game's own test let the runner record since the last line.
static RECORDED: AtomicU64 = AtomicU64::new(0);

/// How much of the graph is held back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Every job.
    All,
    /// The jobs of the second list, every other frame's.
    SecondList,
}

/// What `text` asks to hold back: `skip` all, `half` the second list's,
/// none for anything else.
fn held(text: &str) -> Option<Held> {
    match text.trim() {
        "skip" => Some(Held::All),
        "half" => Some(Held::SecondList),
        _ => None,
    }
}

/// Whether the job at `job` is held back under `held`, the lists starting
/// at `lists`: every job under [`Held::All`], and under
/// [`Held::SecondList`] those that lie in the second list.
fn holds_back(held: Held, job: usize, lists: usize) -> bool {
    match held {
        Held::All => true,
        Held::SecondList => job
            .checked_sub(lists)
            .is_some_and(|offset| (GRAPH_LIST_BYTES..2 * GRAPH_LIST_BYTES).contains(&offset)),
    }
}

/// What the switch asks, read once.
fn asked() -> Option<Held> {
    static ASKED: OnceLock<Option<Held>> = OnceLock::new();
    *ASKED.get_or_init(|| ML_GRAPH.get().and_then(held))
}

/// The runner's test, given its context, the job and two counts of the
/// runner's.
type TakeJob = extern "system" fn(u64, u64, u64, u64) -> u64;

/// In place of the runner's test of whether to record a queued job: no for
/// a job held back, else the game's own answer, a byte, each counted.
extern "system" fn take_job(context: u64, job: u64, first: u64, count: u64) -> u64 {
    let at = usize::try_from(job).unwrap_or(0);
    if asked().is_some_and(|held| holds_back(held, at, LISTS.load(Ordering::Relaxed))) {
        HELD.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    let original =
        unsafe { std::mem::transmute::<usize, TakeJob>(ORIGINAL.load(Ordering::Acquire)) };
    let answer = original(context, job, first, count);
    if answer & 0xFF != 0 {
        RECORDED.fetch_add(1, Ordering::Relaxed);
    }
    answer
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's jobs are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// The line each meter second of `frames` frames: the jobs held back and
/// the jobs recorded, a frame; nothing when the runner asked about none.
fn speak(frames: u64, _long: bool) {
    let held = HELD.swap(0, Ordering::Relaxed);
    let recorded = RECORDED.swap(0, Ordering::Relaxed);
    if held == 0 && recorded == 0 {
        return;
    }
    tracing::info!(
        target: "host",
        held = format_args!("{:.1}", per_frame(held, frames)),
        recorded = format_args!("{:.1}", per_frame(recorded, frames)),
        "the compute graph's jobs held back and recorded, a frame (RAVANA_ML_GRAPH)"
    );
}

/// Puts code in the place of the runner's test of whether to record a
/// queued job, in the image at `base` whose executable hashes to `build`,
/// with `RAVANA_ML_GRAPH` set to `skip` or `half`, its start checked first.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(held) = asked() else {
        return;
    };
    let Some(passes) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.passes)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; its compute graph runs as it does (RAVANA_ML_GRAPH)");
        return;
    };
    let site = passes.graph_job;
    if !patch::holds(base + site.offset, site.start) {
        tracing::warn!(target: "host", offset = format_args!("{:#x}", site.offset), "the game's compute graph runner differs from the known build's; it runs as it does");
        return;
    }
    LISTS.store(base + passes.graph_jobs, Ordering::Relaxed);
    let hook = take_job as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &ORIGINAL) } {
        Ok(()) => {
            ravana_graphics::output::meter::add_speaker(speak);
            tracing::info!(target: "host", ?held, "the game's compute graph is held back, for measuring only (RAVANA_ML_GRAPH)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's compute graph runner could not be taken over; it runs as it does");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GRAPH_LIST_BYTES, Held, held, holds_back, per_frame};

    /// Where the job lists start, as an address.
    const LISTS: usize = 0x1_498F_C320;

    /// `skip` holds every job back and `half` those of the second list
    /// alone, every other frame's; any other text holds none.
    #[test]
    fn the_switch_holds_back_all_or_the_second_list() {
        assert_eq!(held(" skip"), Some(Held::All));
        assert_eq!(held("half\n"), Some(Held::SecondList));
        assert_eq!(held("1"), None);
        let first = LISTS + 104 * 3;
        let second = LISTS + GRAPH_LIST_BYTES + 104 * 3;
        assert!(holds_back(Held::All, first, LISTS));
        assert!(holds_back(Held::All, second, LISTS));
        assert!(!holds_back(Held::SecondList, first, LISTS));
        assert!(holds_back(Held::SecondList, second, LISTS));
        assert!(holds_back(
            Held::SecondList,
            LISTS + GRAPH_LIST_BYTES,
            LISTS
        ));
        assert!(!holds_back(
            Held::SecondList,
            LISTS + 2 * GRAPH_LIST_BYTES,
            LISTS
        ));
        assert!(!holds_back(Held::SecondList, LISTS - 104, LISTS));
    }

    /// A second's counts are told a frame, a second of no frames as one.
    #[test]
    fn counts_are_told_a_frame() {
        assert!((per_frame(900, 30) - 30.0).abs() < 1e-9);
        assert!((per_frame(7, 0) - 7.0).abs() < 1e-9);
    }
}
