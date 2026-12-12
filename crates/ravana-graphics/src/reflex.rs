//! NVIDIA Reflex on an NVIDIA card, `RAVANA_REFLEX` on unless 0: the
//! driver's low latency mode with its boost, which holds the card's clocks
//! up whatever its load. In busy scenes the game waits on the processor,
//! the card idles between frames, and without the boost the driver drops
//! the card to a lower performance state, its memory clock with it, so each
//! frame's work on the card takes longer still.
//!
//! The driver needs two things of a game: a call in which it may sleep,
//! just before a frame's simulation reads its input, and markers that say
//! where each frame's simulation, render submission and present start and
//! end, each with the frame's number. The console's game has neither, so
//! Ravana gives both from the game's own frame ([`book`]): the sleep and the
//! simulation's markers stand around the in-game tick on the update
//! thread, the render submission starts at the origin event on the submit
//! thread, and it ends with the present's start and end around Ravana's
//! present of the frame, wherever that runs.
//!
//! The calls are NVIDIA's driver interface's, `nvapi64.dll` from System32,
//! made on the host device from the first present on, once the swap chain
//! is there. While DLSS Frame Generation runs on Streamline's swap chain,
//! Streamline's Reflex has the device instead: it is set to low latency
//! with the boost where Ravana loads it (`crate::upscale::library`), its
//! markers are frame generation's own (`crate::upscale::markers`), and
//! nothing here calls the driver.
//!
//! The mode follows the frames: low latency with the boost while in-game
//! ticks run and call the sleep, the boost alone while none have for a
//! quarter of a second (the loading screen), as with the low latency mode
//! on and no sleep called the driver holds frames back in the present
//! instead. `RAVANA_REFLEX_SLEEP=0`
//! keeps the boost alone with the markers, never the sleep; so does a
//! build whose tick or frame post could not be taken over, FSR's frame
//! generation, whose swap chain paces its own presents, and three sleeps
//! in a row over 200 ms, said once.
//!
//! Ravana's frame pacing stays as it is: the game's frame interval is kept
//! at the origin event's wait on the submit thread, and the driver is given
//! no interval of its own, so its sleep never paces frames. While the
//! interval holds the frame rate, the card has room between frames and the
//! driver finds next to nothing to sleep; when the card is the limit, the
//! sleep holds the next simulation back by the work queued ahead of it, so
//! the frame is made from newer input and the rate is the card's as before.

mod book;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::nvapi;
use windows::core::Interface;

use book::{Book, Stage};

/// Whether Reflex runs on an NVIDIA card: `RAVANA_REFLEX`, on unless 0.
static REFLEX: Flag = Flag::new("RAVANA_REFLEX", Rule::OnUnlessZero);

/// Whether the driver's sleep runs before the in-game ticks:
/// `RAVANA_REFLEX_SLEEP`, on unless 0; at 0 the boost and the markers run
/// alone.
static REFLEX_SLEEP: Flag = Flag::new("RAVANA_REFLEX_SLEEP", Rule::OnUnlessZero);

/// How long since the last in-game tick began the low latency mode stays
/// on, in milliseconds.
const TICKLESS_MS: u64 = 250;

/// A sleep longer than this, in microseconds, is a long one.
const LONG_SLEEP_US: u64 = 200_000;

/// Long sleeps in a row after which the sleep is given up for the run.
const LONG_IN_A_ROW: u32 = 3;

/// What the driver is asked for on the host device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Mode {
    /// Neither the low latency mode nor the boost.
    Off = 0,
    /// The boost alone: the card's clocks held up; no sleep.
    Boost = 1,
    /// The low latency mode with the boost, the sleep called before each
    /// in-game tick.
    LowLatency = 2,
}

impl Mode {
    /// The mode stored as `byte`; none for a byte no mode is.
    const fn of(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Off),
            1 => Some(Self::Boost),
            2 => Some(Self::LowLatency),
            _ => None,
        }
    }

    /// The driver's mode for this.
    const fn sleep_mode(self) -> nvapi::SleepMode {
        nvapi::SleepMode {
            low_latency: matches!(self, Self::LowLatency),
            boost: !matches!(self, Self::Off),
            minimum_interval_us: 0,
        }
    }
}

/// What Reflex comes to on this card, for the panels and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The low latency mode with the boost: the driver's sleep before each
    /// in-game tick and the markers of the game's frames.
    LowLatency,
    /// The boost alone with the markers, no sleep.
    Boost,
    /// DLSS Frame Generation runs: Streamline's Reflex at low latency with
    /// the boost, frame generation's markers.
    WithGeneration,
    /// DLSS Frame Generation runs with the switch at 0: Streamline's
    /// Reflex at low latency without the boost, as frame generation needs.
    ForGeneration,
    /// The switch keeps it off.
    Off,
    /// Not yet: no present was made.
    Waiting,
    /// The card is not NVIDIA's, or its driver does not offer the mode or
    /// refused it.
    Absent,
}

impl Standing {
    /// Its name in the log.
    pub const fn name(self) -> &'static str {
        match self {
            Self::LowLatency => "low_latency_boost",
            Self::Boost => "boost",
            Self::WithGeneration => "fg_low_latency_boost",
            Self::ForGeneration => "fg_low_latency",
            Self::Off => "off",
            Self::Waiting => "waiting",
            Self::Absent => "absent",
        }
    }

    /// Its name on the panels.
    pub const fn shown(self) -> &'static str {
        match self {
            Self::LowLatency => "ON + BOOST",
            Self::Boost => "BOOST",
            Self::WithGeneration => "ON + BOOST WITH FG",
            Self::ForGeneration => "ON WITH FG",
            Self::Off => "OFF",
            Self::Waiting => "-",
            Self::Absent => "NOT OFFERED",
        }
    }
}

/// Whether a present was made: the swap chain is there.
static PRESENTED: AtomicBool = AtomicBool::new(false);

/// Whether the in-game tick was taken over.
static TICKS_HOOKED: AtomicBool = AtomicBool::new(false);

/// Whether the render thread's frame post was taken over.
static POSTS_HOOKED: AtomicBool = AtomicBool::new(false);

/// The host device as the driver takes it, once looked for: none where the
/// card is not NVIDIA's or its driver does not offer the mode.
static DEVICE: OnceLock<Option<usize>> = OnceLock::new();

/// Whether the driver refused a mode: nothing more is asked of it.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Held while a mode is given to the driver: one thread at a time.
static GIVING: Mutex<()> = Mutex::new(());

/// The modes given so far, a bit each: each said at info the first time.
static SAID: AtomicU8 = AtomicU8::new(0);

/// The mode last given to the driver, [`NONE_GIVEN`] before the first.
static GIVEN: AtomicU8 = AtomicU8::new(NONE_GIVEN);

/// [`GIVEN`] before any mode was given.
const NONE_GIVEN: u8 = u8::MAX;

/// When the last in-game tick began, in [`now_ms`]; [`NEVER`] before one.
static LAST_TICK_MS: AtomicU64 = AtomicU64::new(NEVER);

/// [`LAST_TICK_MS`] before any tick.
const NEVER: u64 = u64::MAX;

/// Whether the sleep was given up for long sleeps.
static SLEEP_GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// Long sleeps in a row so far.
static LONG_SLEEPS: AtomicU32 = AtomicU32::new(0);

/// Sleeps, their microseconds and the longest, markers set, the driver's
/// refusals of a marker or a sleep, changes of mode, and presents made at
/// low latency with those after which the driver held it, since the last
/// line.
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Where [`COUNTS`] counts the sleeps.
const SLEEPS: usize = 0;

/// Where it sums their microseconds.
const SLEPT_US: usize = 1;

/// Where it keeps the longest, in microseconds.
const LONGEST_US: usize = 2;

/// Where it counts the markers set.
const MARKED: usize = 3;

/// Where it counts the calls the driver refused.
const CALLS_REFUSED: usize = 4;

/// Where it counts the changes of mode.
const CHANGES: usize = 5;

/// Where it counts the presents made at low latency.
const LOW_PRESENTS: usize = 6;

/// Where it counts those after which the driver held the low latency mode.
const HELD_PRESENTS: usize = 7;

/// The mean sleep of the last line's second, in microseconds, for the
/// panels.
static SLEEP_SECOND_US: AtomicU64 = AtomicU64::new(0);

/// The frames' numbers.
static BOOK: Mutex<Book> = Mutex::new(Book::new());

/// The frames' numbers, locked.
fn book() -> MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds since the first time asked.
fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Whether Reflex is asked for: `RAVANA_REFLEX`.
pub fn wanted() -> bool {
    REFLEX.on()
}

/// The in-game tick was taken over.
pub fn ticks_hooked() {
    TICKS_HOOKED.store(true, Ordering::Relaxed);
}

/// The render thread's frame post was taken over.
pub fn posts_hooked() {
    POSTS_HOOKED.store(true, Ordering::Relaxed);
}

/// Streamline's Reflex mode, set where frame generation loads it: low
/// latency with the boost, or without it with the switch at 0.
pub(crate) fn streamline_mode() -> u32 {
    if REFLEX.on() {
        crate::upscale::abi::REFLEX_LOW_LATENCY_BOOST
    } else {
        crate::upscale::abi::REFLEX_LOW_LATENCY
    }
}

/// The host device as the driver takes it, looked for once the host is
/// made: on an NVIDIA card whose driver offers the low latency mode, said
/// either way.
fn device() -> Option<usize> {
    if let Some(found) = DEVICE.get() {
        return *found;
    }
    let host = crate::host::made()?;
    *DEVICE.get_or_init(|| {
        if !host.nvidia() {
            return None;
        }
        let offered = nvapi::latency_offered();
        tracing::info!(target: "d3d12", offered, "NVIDIA Reflex asked of the card's driver");
        offered.then(|| host.device().as_raw().expose_provenance())
    })
}

/// The host device when Reflex runs through the driver here: asked for,
/// a present made, not refused, and DLSS Frame Generation not running on
/// Streamline's swap chain.
fn through_driver() -> Option<usize> {
    if !PRESENTED.load(Ordering::Relaxed)
        || !REFLEX.on()
        || REFUSED.load(Ordering::Relaxed)
        || crate::upscale::generation::running()
    {
        return None;
    }
    device()
}

/// The mode for a moment `since_tick` milliseconds after the last in-game
/// tick began (none before one), with the sleep `allowed`, and FSR's
/// frame generation running when `fsr_frames`: low latency with the boost
/// while ticks run and may sleep, else the boost alone.
pub(crate) const fn mode_for(allowed: bool, since_tick: Option<u64>, fsr_frames: bool) -> Mode {
    let ticking = match since_tick {
        Some(ms) => ms <= TICKLESS_MS,
        None => false,
    };
    if allowed && ticking && !fsr_frames {
        Mode::LowLatency
    } else {
        Mode::Boost
    }
}

/// Whether the sleep may run: its switch, both of the game's functions
/// taken over, and not given up.
fn sleep_allowed() -> bool {
    REFLEX_SLEEP.on()
        && TICKS_HOOKED.load(Ordering::Relaxed)
        && POSTS_HOOKED.load(Ordering::Relaxed)
        && !SLEEP_GIVEN_UP.load(Ordering::Relaxed)
}

/// The mode wanted now.
fn wanted_now() -> Mode {
    let last = LAST_TICK_MS.load(Ordering::Relaxed);
    let since = (last != NEVER).then(|| now_ms().saturating_sub(last));
    mode_for(
        sleep_allowed(),
        since,
        crate::upscale::fsr_frames::running(),
    )
}

/// Gives `mode` to the driver for `device` when it is not the one given,
/// one thread at a time, said at info the first time for each mode and at
/// debug after; a refusal said once and nothing more asked.
fn give(device: usize, mode: Mode) {
    if GIVEN.load(Ordering::Acquire) == mode as u8 {
        return;
    }
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    if GIVEN.load(Ordering::Acquire) == mode as u8 || REFUSED.load(Ordering::Relaxed) {
        return;
    }
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>(device);
    let status = unsafe { nvapi::set_sleep_mode(pointer, mode.sleep_mode()) };
    if status != 0 {
        REFUSED.store(true, Ordering::Relaxed);
        tracing::warn!(target: "d3d12", status, ?mode, "NVIDIA Reflex: the driver refused the mode; Reflex stays off");
        return;
    }
    GIVEN.store(mode as u8, Ordering::Release);
    COUNTS[CHANGES].fetch_add(1, Ordering::Relaxed);
    let held = unsafe { nvapi::sleep_status(pointer) }.map(|status| status.low_latency);
    let bit = 1_u8 << (mode as u8);
    if SAID.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::info!(target: "d3d12", ?mode, driver_low_latency = ?held, "NVIDIA Reflex: the driver's mode is set");
    } else {
        tracing::debug!(target: "d3d12", ?mode, driver_low_latency = ?held, "NVIDIA Reflex: the driver's mode is set");
    }
}

/// The mode last given; none before the first.
fn given() -> Option<Mode> {
    Mode::of(GIVEN.load(Ordering::Acquire))
}

/// Sets `stage` of frame `frame` on `device`, counted, a refusal counted
/// apart.
fn mark(device: usize, stage: Stage, frame: u64) {
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>(device);
    let status = unsafe { nvapi::latency_marker(pointer, frame, stage as u32) };
    let counted = if status == 0 { MARKED } else { CALLS_REFUSED };
    COUNTS[counted].fetch_add(1, Ordering::Relaxed);
}

/// How a long sleep of `us` microseconds after `in_a_row` long ones
/// leaves the count: the new count, and whether the sleep is given up.
pub(crate) const fn after_sleep(in_a_row: u32, us: u64) -> (u32, bool) {
    if us <= LONG_SLEEP_US {
        return (0, false);
    }
    let in_a_row = in_a_row.saturating_add(1);
    (in_a_row, in_a_row >= LONG_IN_A_ROW)
}

/// The driver's sleep on `device`, timed and counted; three long ones in
/// a row give it up for the run, said once.
fn sleep(device: usize) {
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>(device);
    let began = Instant::now();
    let status = unsafe { nvapi::sleep(pointer) };
    let us = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    if status != 0 {
        COUNTS[CALLS_REFUSED].fetch_add(1, Ordering::Relaxed);
    }
    COUNTS[SLEEPS].fetch_add(1, Ordering::Relaxed);
    COUNTS[SLEPT_US].fetch_add(us, Ordering::Relaxed);
    COUNTS[LONGEST_US].fetch_max(us, Ordering::Relaxed);
    let (in_a_row, give_up) = after_sleep(LONG_SLEEPS.load(Ordering::Relaxed), us);
    LONG_SLEEPS.store(in_a_row, Ordering::Relaxed);
    if give_up && !SLEEP_GIVEN_UP.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", ms = us / 1_000, "NVIDIA Reflex: the driver slept over 200 ms three times in a row; the sleep is given up and the boost runs alone");
    }
}

/// The update thread is about to run an in-game tick: the mode follows
/// the ticks, the driver's sleep runs while it is low latency, and the
/// tick's frame is numbered and its simulation started.
pub fn tick_begins() {
    let Some(device) = through_driver() else {
        return;
    };
    LAST_TICK_MS.store(now_ms(), Ordering::Relaxed);
    give(device, wanted_now());
    if given() == Some(Mode::LowLatency) {
        sleep(device);
    }
    book().tick_begins(&mut |stage, frame| mark(device, stage, frame));
}

/// The in-game tick returned: its frame's simulation ends.
pub fn tick_ends() {
    let Some(device) = through_driver() else {
        return;
    };
    book().tick_ends(&mut |stage, frame| mark(device, stage, frame));
}

/// The update thread flips the frame heaps: the tick's frame is built.
pub fn frame_built() {
    if through_driver().is_some() {
        book().flipped();
    }
}

/// The render thread posts a frame's token item with `token`, 0 for a new
/// frame.
pub fn frame_posted(token: u64) {
    if through_driver().is_some() {
        book().posted(token);
    }
}

/// The submit thread begins a frame at the origin event: its render
/// submission starts.
pub(crate) fn submit_begins() {
    let Some(device) = through_driver() else {
        return;
    };
    book().submit_begins(&mut |stage, frame| mark(device, stage, frame));
}

/// The game calls its present of `present`, its presents' count: the
/// frame waits for Ravana's present of it.
pub(crate) fn game_presents(present: u64) {
    if through_driver().is_some() {
        book().game_presents(present);
    }
}

/// Ravana's present begins, of the game's present `title` where it shows
/// one: the mode follows the ticks, and the frame's render submission ends
/// and its present starts. The frame's number, for [`present_ends`].
pub(crate) fn present_begins(title: Option<u64>) -> Option<u64> {
    PRESENTED.store(true, Ordering::Relaxed);
    let device = through_driver()?;
    give(device, wanted_now());
    let present = title?;
    book().host_presents(present, &mut |stage, frame| mark(device, stage, frame))
}

/// Ravana's present of frame `frame` was made: its present ends, and at
/// low latency whether the driver held it at the present is counted.
pub(crate) fn present_ends(frame: Option<u64>) {
    let Some(device) = through_driver() else {
        return;
    };
    if let Some(frame) = frame {
        mark(device, Stage::PresentEnd, frame);
    }
    if given() != Some(Mode::LowLatency) {
        return;
    }
    let pointer = std::ptr::with_exposed_provenance_mut::<c_void>(device);
    if let Some(status) = unsafe { nvapi::sleep_status(pointer) } {
        COUNTS[LOW_PRESENTS].fetch_add(1, Ordering::Relaxed);
        if status.low_latency {
            COUNTS[HELD_PRESENTS].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// What Reflex comes to now.
pub fn standing() -> Standing {
    if crate::upscale::generation::running() {
        return if REFLEX.on() {
            Standing::WithGeneration
        } else {
            Standing::ForGeneration
        };
    }
    if !REFLEX.on() {
        return Standing::Off;
    }
    if REFUSED.load(Ordering::Relaxed) || matches!(DEVICE.get(), Some(None)) {
        return Standing::Absent;
    }
    match given() {
        Some(Mode::LowLatency) => Standing::LowLatency,
        Some(Mode::Boost) => Standing::Boost,
        Some(Mode::Off) => Standing::Off,
        None if crate::host::made().is_some_and(|host| !host.nvidia()) => Standing::Absent,
        None => Standing::Waiting,
    }
}

/// What the panels show of Reflex.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// What it comes to.
    pub standing: Standing,
    /// The mean sleep before an in-game tick over the last line's second,
    /// in milliseconds, while the sleep runs.
    pub sleep_ms: Option<f64>,
}

/// What the panels show of Reflex now: none on a card not NVIDIA's.
pub fn shown() -> Option<Shown> {
    if !crate::host::nvidia_card() {
        return None;
    }
    let standing = standing();
    let sleep_ms = (standing == Standing::LowLatency).then(|| {
        let us = SLEEP_SECOND_US.load(Ordering::Relaxed);
        f64::from(u32::try_from(us).unwrap_or(u32::MAX)) / 1_000.0
    });
    Some(Shown { standing, sleep_ms })
}

/// Tells, once a second, what Reflex comes to: the mode with whether the
/// low latency mode and the boost are on, the share of presents made at
/// low latency after which the driver held it (a dash with none; the
/// driver holds it only at presents a window shows), the sleeps before
/// in-game ticks with their mean and longest, the markers set and the
/// calls refused, the presents that carried a tick's number and those with
/// one of their own, frames built or posted and never begun, presents
/// whose call was no longer waiting, and changes of mode; on an NVIDIA
/// card only, nothing while it is off or waiting.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's sleeps and microseconds are far below 2^52"
)]
pub fn line() {
    let [
        sleeps,
        slept,
        longest,
        marked,
        refused,
        changes,
        low_presents,
        held_presents,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let counts = book().counts_since();
    let mean_us = slept / sleeps.max(1);
    SLEEP_SECOND_US.store(mean_us, Ordering::Relaxed);
    let standing = standing();
    if matches!(
        standing,
        Standing::Off | Standing::Waiting | Standing::Absent
    ) {
        return;
    }
    let driver_low_latency = if low_presents == 0 {
        String::from("-")
    } else {
        format!("{:.2}", held_presents as f64 / low_presents as f64)
    };
    tracing::info!(
        target: "d3d12",
        reflex = standing.name(),
        low_latency = matches!(standing, Standing::LowLatency | Standing::WithGeneration | Standing::ForGeneration),
        boost = matches!(standing, Standing::LowLatency | Standing::Boost | Standing::WithGeneration),
        driver_low_latency = %driver_low_latency,
        sleeps,
        sleep_ms = format_args!("{:.2}", mean_us as f64 / 1_000.0),
        sleep_max_ms = format_args!("{:.2}", longest as f64 / 1_000.0),
        markers = marked,
        refused,
        presents_ticked = counts.ticked,
        presents_own = counts.own,
        not_begun = counts.not_begun,
        not_run = counts.not_run,
        unmatched = counts.unmatched,
        mode_changes = changes,
        "NVIDIA Reflex"
    );
}
