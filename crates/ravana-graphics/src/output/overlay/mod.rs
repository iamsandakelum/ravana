//! Ravana's panels over the game's picture, each shown and hidden with a
//! key of Ravana's own: F1 the counter, a pill of one line of the frame
//! rate the game draws, with the rate frame generation shows after it only
//! while it makes frames; F2 the full panel of the frames, the card's work and
//! memory, the PC and their history; F3 the extended figures, where a
//! frame's time goes. All may show at once, the counter in the corner, the
//! full panel under it and the extended figures beside the full panel, or
//! under the counter without it. F4, or a pad's View and Menu pressed
//! together, opens the settings menu at the top in the middle of the
//! picture, over the panels, in their letters; while it is open the game
//! gets no input. Their letters are as large as text at the display's own
//! scale, thirteen points at the medium size, a little smaller or larger
//! as `[overlay] size` in the settings file or `RAVANA_OVERLAY_SIZE` says,
//! and every line's letters are as large as a row's. `RAVANA_OVERLAY=0`
//! turns the panels and the menu off.
//!
//! The panels must never cost the game a frame. These rules keep it so,
//! and every change here keeps to them:
//!
//! 1. Nothing new runs on the game's threads, the submitting thread, the
//!    submission line or the recording threads: no lock, no allocation, no
//!    call into the system and no new work. While a panel of frame times
//!    shows, a present notes its moment in a ring of fixed size with one
//!    atomic step to claim a slot and one to fill it; every other figure is
//!    read from counters kept already, or published by work that runs
//!    already (the meter's once-a-second line, the sweep of the card's
//!    room, the build queue's count as it changes under its lock, DLSS's
//!    sizes when they change), with a store or two.
//! 2. The figures are gathered and the panels drawn on one thread of the
//!    overlay's own, at the lowest priority, run for efficiency on the
//!    efficiency cores, and awake only while a panel shows. Four times a
//!    second it reads the presents' moments; once a second the process's
//!    memory, the card's budget and how busy its 3D engine was, and once
//!    the machine's description; it redraws
//!    the counter four times a second and the full panel twice, into
//!    buffers kept from one drawing to the next, and hands the newest over
//!    with one atomic swap, through the handoff module. It shares no lock
//!    with the presenter and takes none a busy thread takes: a lock held by
//!    a thread of the lowest priority could hold that thread up. The
//!    menu's presses come from the input's own thread through a ring with
//!    one atomic step to claim a slot and one to fill it, each waking the
//!    overlay's thread, which draws the menu again only when it changed;
//!    closed, the menu makes no press and the thread does not look.
//! 3. The presenter records one copy of each opaque panel, the menu among
//!    them, into the back buffer, and one draw of the covered one, the
//!    counter's pill, laid over it by the card's blender, from the card's
//!    memory, where a panel is uploaded once each time it changes; the
//!    program is made on the overlay's thread.
//!    It never waits for a drawing and keeps showing the last one while no
//!    newer one is ready. With no panel showing, a present reads one atomic
//!    flag and does nothing more.
//! 4. While frame generation runs, the panels also go into a layer of their
//!    own, tagged as the interface frame generation lays over the frames
//!    it makes, opaque where the panels are, the pill with its cover, and
//!    clear elsewhere, so the text it would smear by interpolating the
//!    picture shows sharp; the layer is written only when a panel changes.
//! 5. No present is added, no fence waited for and the card never stands
//!    idle for a panel. Shown, a present spends under 0.05 ms of the
//!    presenter's time and of the card's on the panels.
//! 6. What the presenter spends on the panels is counted and told once a
//!    second while one shows, by the overlay's thread, so a run compares
//!    the frame rate with the panel shown and hidden.

mod blend;
mod covering;
mod extended;
mod figures;
mod fit;
mod frames;
mod handoff;
mod limit;
pub mod menu;
mod paint;
mod panel;
mod pill;
mod ring;
#[cfg(test)]
mod scenes;
pub(crate) mod screen;
mod sheets;
mod shown;
mod status;
mod texels;
mod told;
mod whole;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::overlay::PanelSize;
use ravana_core::switches::{Flag, Rule, Text};

pub use figures::{line_second, lists_second, memory_told, second};
pub(crate) use sheets::Output;
pub(crate) use shown::{Recorded, Shown};
pub use told::{
    Pad, RamTold, ages_second, allotments_second, asked_second, audio_second, barrier_gpu_second,
    barriers_second, checks_second, clamps_kept, closes_second, console_second, detail_second,
    drops_second, fed_second, gaps_second, heaps_second, holds_second, landings_second,
    made_second, moves_second, pacing_second, pad_told, passes_second, pool_told, promised_second,
    queued_second, queues_second, ram_told, rays_off, relay_second, scratch_minute, sends_second,
    staged_second, staging_second, standing_second, states_second, sweep_second, watch_second,
};

use handoff::Reader;
use sheets::Slot;

/// Whether the panels may show at all: `RAVANA_OVERLAY`, on unless 0.
static OVERLAY: Flag = Flag::new("RAVANA_OVERLAY", Rule::OnUnlessZero);

/// How large the panels are drawn, over the settings file's size:
/// `RAVANA_OVERLAY_SIZE`, small, medium or large.
static SIZE_SWITCH: Text = Text::new("RAVANA_OVERLAY_SIZE");

/// How large the panels are drawn as the settings file says, by the size's
/// place among [`PanelSize::ALL`]; medium until told.
static SIZE: AtomicU8 = AtomicU8::new(1);

/// The game's window, as an address, once the presenter is made; 0 before.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// What shows, a bit for each panel; 0 while none does, all a present
/// reads then.
static SHOWING: AtomicU32 = AtomicU32::new(0);

/// The bit of [`SHOWING`] for the counter.
const COUNTER: u32 = 1;

/// The bit of [`SHOWING`] for the full status panel.
const STATUS: u32 = 2;

/// The bit of [`SHOWING`] for the extended figures.
const EXTENDED: u32 = 4;

/// The bit of [`SHOWING`] for the settings menu.
const MENU: u32 = 8;

/// The bit of [`SHOWING`] for the cover over the whole picture while a run
/// records the book of pipelines.
const COVER: u32 = 16;

/// The moment the presents' moments are counted from, set before the
/// first panel shows.
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The presents' moments while a panel shows.
static RING: ring::Ring = ring::Ring::new();

/// The output the presenter last drew panels into, as a word; 0 before.
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The presenter's end of the handoff, until the presenter takes it.
static READER: Mutex<Option<Reader<Slot>>> = Mutex::new(None);

/// Whether the presenter asks for a layer for frame generation.
static LAYER_WANTED: AtomicBool = AtomicBool::new(false);

/// What the presenter spent on the panels since the last line: presents,
/// nanoseconds, uploads, the bytes the card copied, and the longest
/// present's nanoseconds.
static SPENT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Where [`SPENT`] counts presents.
const PRESENTS: usize = 0;

/// Where it counts nanoseconds.
const NANOS: usize = 1;

/// Where it counts uploads.
const UPLOADS: usize = 2;

/// Where it counts the bytes the card copied.
const BYTES: usize = 3;

/// Where it keeps the longest present's nanoseconds.
const LONGEST: usize = 4;

/// One of Ravana's keys for its panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// F1, the counter.
    Counter,
    /// F2, the full status panel.
    Status,
    /// F3, the extended figures.
    Extended,
    /// F4, the settings menu.
    Menu,
}

/// Takes a press of one of Ravana's panel keys: F1 shows or hides the
/// counter, F2 the full panel, F3 the extended figures and F4 the settings
/// menu, each on its own. Nothing while `RAVANA_OVERLAY=0`.
pub fn pressed(key: Key) {
    if !OVERLAY.on() {
        return;
    }
    EPOCH.get_or_init(Instant::now);
    let (bit, name) = match key {
        Key::Counter => (COUNTER, "F1: the counter"),
        Key::Status => (STATUS, "F2: the full panel"),
        Key::Extended => (EXTENDED, "F3: the extended figures"),
        Key::Menu => (MENU, "F4: the settings menu"),
    };
    let before = SHOWING.fetch_xor(bit, Ordering::AcqRel);
    let now = if before & bit == 0 { "shown" } else { "hidden" };
    tracing::info!(target: "host", now, "{name}");
    worker::wake();
}

/// Covers the whole picture, from the next present on, with a panel
/// saying the run is not play but Ravana learning the game's pipelines,
/// and how far the recording is, as a run recording the book shows it;
/// nothing while `RAVANA_OVERLAY=0`.
pub fn cover_for_recording() {
    if !OVERLAY.on() {
        return;
    }
    EPOCH.get_or_init(Instant::now);
    SHOWING.fetch_or(COVER, Ordering::AcqRel);
    tracing::info!(target: "host", "the picture is covered while the book is recorded");
    worker::wake();
}

/// Draws the panels at `size`, as `[overlay] size` in the settings file
/// says; `RAVANA_OVERLAY_SIZE` wins over it.
pub fn set_size(size: PanelSize) {
    let place = PanelSize::ALL
        .iter()
        .position(|&known| known == size)
        .unwrap_or(1);
    SIZE.store(u8::try_from(place).unwrap_or(1), Ordering::Relaxed);
}

/// How large the panels are drawn: `RAVANA_OVERLAY_SIZE` when it names a
/// size, else as the settings file says.
fn panel_size() -> PanelSize {
    SIZE_SWITCH
        .get()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| {
            PanelSize::ALL
                .get(usize::from(SIZE.load(Ordering::Relaxed)))
                .copied()
                .unwrap_or_default()
        })
}

/// Tells the panels the window they are drawn over, an address.
pub(crate) fn tell_window(window: usize) {
    WINDOW.store(window, Ordering::Relaxed);
}

/// The dots per inch the game's window is drawn at, as its display's scale
/// sets them; 96 before the window is known.
fn dpi() -> u32 {
    match WINDOW.load(Ordering::Relaxed) {
        0 => 96,
        window => ravana_sys::window::dpi(window),
    }
}

/// Whether the settings menu is open: while it is, the input sends it the
/// keys, the mouse and the pads, and the game gets none of them.
pub fn menu_open() -> bool {
    SHOWING.load(Ordering::Relaxed) & MENU != 0
}

/// Whether a panel can show: the overlay's thread runs.
fn can_show() -> bool {
    worker::running()
}

/// Opens the menu for a box of text and wakes the overlay's thread.
fn open_for_text() {
    SHOWING.fetch_or(MENU, Ordering::AcqRel);
    worker::wake();
}

/// Takes a press for the settings menu, made by a pad when `by_pad`, from
/// the input's thread: one atomic step to claim a slot of the presses'
/// ring and one to fill it, and the overlay's thread woken. Nothing while
/// the menu is closed.
pub fn menu_press(press: menu::Press, by_pad: bool) {
    if !menu_open() {
        return;
    }
    menu::PRESSES.send(press, by_pad);
    worker::wake();
}

/// Notes a present the title made at `now`, while a panel shows; with
/// none, one atomic read and nothing more.
pub fn presented(now: Instant) {
    if SHOWING.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(epoch) = EPOCH.get() else {
        return;
    };
    let micros = now.saturating_duration_since(*epoch).as_micros();
    RING.note(u64::try_from(micros).unwrap_or(u64::MAX));
}

/// Whether the extended figures show.
fn extended() -> bool {
    SHOWING.load(Ordering::Relaxed) & EXTENDED != 0
}

/// Whether the full panel or the extended figures show, either of which
/// reads the figures published while one does.
fn figures_shown() -> bool {
    SHOWING.load(Ordering::Relaxed) & (STATUS | EXTENDED) != 0
}

/// Whether any panel shows.
pub(crate) fn showing() -> bool {
    SHOWING.load(Ordering::Relaxed) != 0
}

/// Tells the overlay's thread the output the presenter draws panels into,
/// as a word.
fn tell_output(word: u64) {
    OUTPUT.store(word, Ordering::Release);
}

/// Hands the presenter's end of the handoff to the presenter.
fn give_reader(reader: Reader<Slot>) {
    *READER.lock().unwrap_or_else(PoisonError::into_inner) = Some(reader);
}

/// The presenter's end of the handoff, the first time it asks after the
/// overlay's thread started; none before, or while the thread hands it.
fn take_reader() -> Option<Reader<Slot>> {
    READER.try_lock().ok()?.take()
}

/// Asks the overlay's thread for a layer for frame generation.
fn want_layer() {
    if !LAYER_WANTED.load(Ordering::Relaxed) {
        LAYER_WANTED.store(true, Ordering::Relaxed);
    }
}

/// Counts what a present spent on the panels: `spent` of the presenter's
/// time, `bytes` the card copies, and an upload when `uploaded`.
fn note_spent(spent: Duration, bytes: u64, uploaded: bool) {
    let nanos = u64::try_from(spent.as_nanos()).unwrap_or(u64::MAX);
    SPENT[PRESENTS].fetch_add(1, Ordering::Relaxed);
    SPENT[NANOS].fetch_add(nanos, Ordering::Relaxed);
    SPENT[BYTES].fetch_add(bytes, Ordering::Relaxed);
    if uploaded {
        SPENT[UPLOADS].fetch_add(1, Ordering::Relaxed);
    }
    SPENT[LONGEST].fetch_max(nanos, Ordering::Relaxed);
}
