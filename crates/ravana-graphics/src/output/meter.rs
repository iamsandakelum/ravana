//! The frame meter (spec 03 3.16, spec 04 3.11.7). Each present is counted
//! with the milliseconds since the one before. Once a second has passed
//! the meter speaks: the frames presented with their rate and times and
//! the card's clocks, heat, power, performance state and how busy it was
//! as its driver last told them ([`super::card_state`]), what a frame cost, its preparing in
//! parts, then the line each other part of the runtime gives for the
//! second, with its longer line every five seconds; and the window's caption
//! follows the frame rate. Each line is a message and named figures.
//! Every present the
//! title makes is counted, whether a picture shows or not, so the frame
//! rate is the title's own. The meter speaks on a thread of its own unless
//! `RAVANA_METER_ASIDE=0`, so the present that ends a second waits for
//! none of its lines. Once a minute it says the frame time lows of play,
//! the last minute's and the session's ([`super::lows`]), and the
//! session's again at its end ([`say_lows`]); each second with a frame
//! over 50 ms, what held those frames ([`super::slow`]).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::cpu::Priority;

use super::caption;
use super::costs::{PARTS, Part};
use super::lows::{self, Lows, Minute, Told, WORLD_DRAWS};
use super::slow::Slow;

/// Room kept for a second's intervals.
const ROOM: usize = 512;

/// How long the meter waits at least between its lines.
const SECOND: Duration = Duration::from_secs(1);

/// How many of its seconds pass between the longer lines.
const LONG_EVERY: u64 = 5;

/// How many of its seconds pass between the lines of the lows.
const LOWS_EVERY: u64 = 60;

/// Whether the second the meter last spoke drew the world, so the frames
/// presented now are of play: [`WORLD_DRAWS`] draws a frame or more.
static PLAY: AtomicBool = AtomicBool::new(false);

/// Milliseconds above which a frame is counted as slow.
const SLOW: f64 = 50.0;

/// Milliseconds above which a frame is counted as very slow.
const VERY_SLOW: f64 = 100.0;

/// What the frame-rate line gives per frame besides the rate: figures
/// other parts of the runtime gather.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Figures {
    /// Milliseconds preparing frames, in all.
    pub preparing: f64,
    /// Copies to the card: milliseconds and megabytes.
    pub copies: (f64, f64),
    /// Texture uploads: milliseconds and megabytes.
    pub textures: (f64, f64),
    /// Milliseconds the card ran our work.
    pub card: f64,
    /// Copying back from the card: milliseconds and megabytes.
    pub copying_back: (f64, f64),
    /// Draws.
    pub draws: f64,
    /// Draws dropped without a host pipeline, and of those how many had
    /// theirs being made.
    pub dropped: (f64, f64),
    /// Indirect draws.
    pub indirect: f64,
    /// Milliseconds frames were held: by the staging of uploads, by
    /// queues for signals, and by draws and dispatches for pipelines.
    pub held: (f64, f64, f64),
    /// Milliseconds of each part of preparing, in the order of [`Part`].
    pub parts: [f64; PARTS],
}

impl Figures {
    /// Milliseconds of preparing's `part`.
    pub fn part(&self, part: Part) -> f64 {
        self.parts[part as usize]
    }

    /// Milliseconds of preparing in none of its parts.
    pub fn unparted(&self) -> f64 {
        (self.preparing - self.parts.iter().sum::<f64>()).max(0.0)
    }
}

/// What gives [`Figures`] for a second of `frames` frames.
pub type FigureSource = fn(frames: u64) -> Figures;

/// What another part of the runtime says for a second of `frames` frames,
/// its longer line too when `long`: lines it logs itself.
pub type Speaker = fn(frames: u64, long: bool);

/// The source of the frame-rate line's figures, once one is set.
static FIGURES: Mutex<Option<FigureSource>> = Mutex::new(None);

/// The parts that speak after the frame rate, in the order they asked.
static SPEAKERS: Mutex<Vec<Speaker>> = Mutex::new(Vec::new());

/// The frame rate taken before the meter has measured one.
pub const FIRST_RATE: f64 = 30.0;

/// The title's presents as they are counted: the meter, the last present,
/// for the gaps the launcher's live panel is given, and the frame rate the
/// meter last measured.
#[derive(Debug)]
struct Counted {
    /// The meter.
    meter: Meter,
    /// The last present.
    last: Option<Instant>,
    /// The frame rate last measured.
    rate: f64,
}

/// The title's presents counted so far.
static COUNTED: Mutex<Option<Counted>> = Mutex::new(None);

/// Whether a test has the meter speak as presents pass its seconds: none
/// does unless it says, as the meter takes every part's counts when it
/// speaks, so a test presenting beside another that reads counts it made
/// would take them from under it.
#[cfg(test)]
pub(crate) static SPEAKS_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether the meter speaks on a thread of its own, so the present that
/// ends a second waits for none of its lines: `RAVANA_METER_ASIDE`, on
/// unless 0.
static ASIDE: Flag = Flag::new("RAVANA_METER_ASIDE", Rule::OnUnlessZero);

/// The most seconds waiting for the meter's thread; one handed past them
/// leaves the oldest unspoken, counted.
pub(crate) const WAITING_MOST: usize = 4;

/// Seconds handed to a thread that speaks them, and its wake.
#[derive(Debug)]
pub(crate) struct Handed {
    /// The seconds waiting, the oldest first, each with the window its
    /// caption follows.
    waiting: Mutex<VecDeque<(Second, usize)>>,
    /// Woken as a second is handed.
    came: Condvar,
    /// The seconds left unspoken as newer ones came, so far.
    dropped: AtomicU64,
}

impl Handed {
    /// None handed.
    pub(crate) const fn new() -> Self {
        Self {
            waiting: Mutex::new(VecDeque::new()),
            came: Condvar::new(),
            dropped: AtomicU64::new(0),
        }
    }

    /// Hands `second`, with the window its caption follows, to the thread;
    /// with [`WAITING_MOST`] waiting the oldest of them goes unspoken,
    /// counted.
    pub(crate) fn hand(&self, second: &Second, window: usize) {
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            if waiting.len() >= WAITING_MOST {
                waiting.pop_front();
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            waiting.push_back((*second, window));
        }
        self.came.notify_one();
    }

    /// The oldest second waiting, with its window, waited for.
    pub(crate) fn next(&self) -> (Second, usize) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(next) = waiting.pop_front() {
                return next;
            }
            waiting = self
                .came
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The seconds left unspoken so far.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Speaks each second handed by `speak`, in the order handed, for ever,
    /// saying the first time seconds went unspoken.
    pub(crate) fn serve(&self, speak: fn(&Second, usize)) {
        let mut said = false;
        loop {
            let (second, window) = self.next();
            speak(&second, window);
            if !said && self.dropped() > 0 {
                said = true;
                tracing::warn!(target: "host", dropped = self.dropped(), "the meter's thread fell behind: seconds went unspoken");
            }
        }
    }
}

/// The seconds handed to the meter's thread.
static HANDED: Handed = Handed::new();

/// Whether the meter's thread runs, started at the first ask.
static STARTED: OnceLock<bool> = OnceLock::new();

/// Whether the meter speaks on its own thread: as `RAVANA_METER_ASIDE`
/// says, never in tests, whose meter speaks where it counts; the sweep's
/// lines are told on it as well.
pub(crate) fn aside() -> bool {
    !cfg!(test) && ASIDE.on()
}

/// Starts `serve` on a thread named `name`, placed as [`place`] places
/// it, its panic ending the run as one on the present's thread would;
/// whether it started, warned of when Windows refuses the thread.
pub(crate) fn start(name: &str, serve: fn()) -> bool {
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            place();
            if catch_unwind(AssertUnwindSafe(serve)).is_err() {
                crate::failure::fail("the meter's thread panicked");
            }
        });
    if let Err(error) = &spawned {
        tracing::warn!(target: "host", %error, "the meter has no thread: it speaks where the presents are counted");
    }
    spawned.is_ok()
}

/// Places the calling thread, the meter's: above normal, as Ravana's
/// helpers and the frame's threads run, so it is never left waiting
/// behind lesser work while it holds a lock they take, and off the
/// fastest cores, where those threads run, where a processor tells them
/// apart (`ravana_sys::cpu::other_sets`).
fn place() {
    if let Err(error) = ravana_sys::cpu::set_current_thread_priority(Priority::AboveNormal) {
        tracing::debug!(target: "host", %error, "the meter's thread keeps its priority");
    }
    let others = ravana_sys::cpu::other_sets().unwrap_or_default();
    if others.is_empty() {
        return;
    }
    if let Err(error) = ravana_sys::cpu::keep_current_thread_on(&others) {
        tracing::debug!(target: "host", %error, "the meter's thread runs on any core");
    }
}

/// Speaks every second handed to the meter's thread, for ever.
fn serve_handed() {
    HANDED.serve(speak);
}

/// Hands `second`, with the window its caption follows, to the meter's
/// thread, started at the first; speaks it here where the thread did not
/// start.
fn hand(second: &Second, window: usize) {
    if *STARTED.get_or_init(|| start("ravana-meter", serve_handed)) {
        HANDED.hand(second, window);
    } else {
        speak(second, window);
    }
}

/// Counts a present the title made at `now` in the meter and the
/// launcher's live panel's vitals; once a second has passed the meter
/// speaks, the caption of `window` (an address; 0 for none) following it:
/// on its own thread, `aside`, else here, in tests only where one asks,
/// `SPEAKS_TESTED`.
pub fn count(now: Instant, window: usize) {
    let spoken = {
        let mut counted = COUNTED.lock().unwrap_or_else(PoisonError::into_inner);
        let counted = counted.get_or_insert_with(|| Counted {
            meter: Meter::new(now),
            last: None,
            rate: FIRST_RATE,
        });
        let gap = counted.last.replace(now).map(|last| {
            u32::try_from(now.saturating_duration_since(last).as_micros()).unwrap_or(u32::MAX)
        });
        ravana_core::vitals::presented(gap);
        counted.meter.play = PLAY.load(Ordering::Relaxed);
        let spoken = counted.meter.present(now);
        if let Some(second) = &spoken {
            counted.rate = second.fps();
        }
        spoken
    };
    if let Some(second) = spoken {
        #[cfg(test)]
        if !SPEAKS_TESTED.load(Ordering::Relaxed) {
            return;
        }
        if aside() {
            hand(&second, window);
        } else {
            speak(&second, window);
        }
    }
}

/// The frame rate the meter last measured, [`FIRST_RATE`] before it has.
pub fn rate() -> f64 {
    COUNTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(FIRST_RATE, |counted| counted.rate)
}

/// The frame time lows of play since the start; none before a frame of
/// play.
pub fn session_lows() -> Option<Told> {
    COUNTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|counted| counted.meter.lows.session())
}

/// Says the frame time lows of play over the whole session, for its end,
/// once whichever way the process ends.
pub fn say_lows() {
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Ordering::AcqRel) {
        return;
    }
    let (session, left_out) = COUNTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or((None, 0), |counted| {
            (counted.meter.lows.session(), counted.meter.lows.left_out())
        });
    lows::say_session(session, left_out);
}

/// Sets what gives the frame-rate line's figures.
pub fn set_figures(source: FigureSource) {
    *FIGURES.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
}

/// Adds `speaker` to the parts that speak each meter second, once.
pub fn add_speaker(speaker: Speaker) {
    let mut speakers = SPEAKERS.lock().unwrap_or_else(PoisonError::into_inner);
    if !speakers
        .iter()
        .any(|&known| std::ptr::fn_addr_eq(known, speaker))
    {
        speakers.push(speaker);
    }
}

/// The frame times of a meter second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Times {
    /// The intervals measured.
    pub frames: u64,
    /// The median interval, in milliseconds.
    pub median: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// The 99th percentile.
    pub p99: f64,
    /// The longest interval.
    pub longest: f64,
    /// Intervals over 50 ms.
    pub over_50: u64,
    /// Intervals over 100 ms.
    pub over_100: u64,
}

/// A meter second: its frame times, the presents counted and how long it
/// lasted, and at each minute's end the lows of play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Second {
    /// The frame times.
    pub times: Times,
    /// Presents counted in it.
    pub presents: u64,
    /// How long it lasted.
    pub length: Duration,
    /// Its place among the meter's seconds, the first 1.
    pub number: u64,
    /// The lows of play of the minute it ends and since the start, at
    /// every sixtieth second.
    pub lows: Option<Minute>,
    /// Its frames over 50 ms and what held them; none without one.
    pub slow: Option<Slow>,
}

impl Second {
    /// Frames a second.
    #[expect(
        clippy::cast_precision_loss,
        reason = "presents in a second are far below 2^52"
    )]
    pub fn fps(&self) -> f64 {
        let seconds = self.length.as_secs_f64();
        if seconds > 0.0 {
            self.presents as f64 / seconds
        } else {
            0.0
        }
    }

    /// Milliseconds a frame.
    #[expect(
        clippy::cast_precision_loss,
        reason = "presents in a second are far below 2^52"
    )]
    pub fn milliseconds(&self) -> f64 {
        if self.presents == 0 {
            0.0
        } else {
            self.length.as_secs_f64() * 1000.0 / self.presents as f64
        }
    }

    /// Whether the longer lines are given this second.
    pub fn long(&self) -> bool {
        self.number.is_multiple_of(LONG_EVERY)
    }
}

/// A presenter's meter.
#[derive(Debug, Clone)]
pub struct Meter {
    /// The milliseconds between presents this second.
    intervals: Vec<f64>,
    /// The last present.
    previous: Option<Instant>,
    /// When this second began.
    began: Instant,
    /// Presents this second.
    presents: u64,
    /// Seconds spoken so far.
    seconds: u64,
    /// The frame times of play, the last minute's and the session's.
    lows: Lows,
    /// Whether the frames presented now are of play.
    pub play: bool,
    /// What can hold a frame, its totals at the last present.
    held: [u64; ravana_core::held::KINDS],
    /// This second's frames over 50 ms and what held them.
    slow: Slow,
}

impl Meter {
    /// A meter whose first second begins at `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            intervals: Vec::with_capacity(ROOM),
            previous: None,
            began: now,
            presents: 0,
            seconds: 0,
            lows: Lows::default(),
            play: false,
            held: [0; ravana_core::held::KINDS],
            slow: Slow::default(),
        }
    }

    /// Counts a present made at `now`, its interval among the lows as of
    /// play or left out as `play` says; once a second has passed since the
    /// second began, the second, with the lows at every sixtieth, and the
    /// next one begins.
    pub fn present(&mut self, now: Instant) -> Option<Second> {
        let held = ravana_core::held::read();
        if let Some(previous) = self.previous {
            let interval = now.saturating_duration_since(previous);
            let micros = u64::try_from(interval.as_micros()).unwrap_or(u64::MAX);
            self.intervals.push(interval.as_secs_f64() * 1000.0);
            self.lows.add(micros, self.play);
            self.slow.add(micros, &held, &self.held);
        }
        self.held = held;
        self.previous = Some(now);
        self.presents += 1;
        let length = now.saturating_duration_since(self.began);
        if length < SECOND {
            return None;
        }
        self.seconds += 1;
        let second = Second {
            times: times(&mut self.intervals),
            presents: self.presents,
            length,
            number: self.seconds,
            lows: self
                .seconds
                .is_multiple_of(LOWS_EVERY)
                .then(|| self.lows.take_minute()),
            slow: (self.slow.frames > 0).then(|| std::mem::take(&mut self.slow)),
        };
        self.intervals.clear();
        self.presents = 0;
        self.began = now;
        Some(second)
    }
}

/// The frame times of `intervals`, which it sorts.
fn times(intervals: &mut [f64]) -> Times {
    intervals.sort_by(f64::total_cmp);
    let at = |share: f64| -> f64 {
        match intervals.len() {
            0 => 0.0,
            count => {
                let last = count - 1;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    reason = "an index within a vector of at most a few thousand"
                )]
                let index = ((last as f64) * share).round() as usize;
                intervals[index.min(last)]
            }
        }
    };
    Times {
        frames: intervals.len() as u64,
        median: at(0.5),
        p95: at(0.95),
        p99: at(0.99),
        longest: intervals.last().copied().unwrap_or(0.0),
        over_50: intervals
            .iter()
            .filter(|&&interval| interval > SLOW)
            .count() as u64,
        over_100: intervals
            .iter()
            .filter(|&&interval| interval > VERY_SLOW)
            .count() as u64,
    }
}

/// The binds' sets a frame over `frames` frames and those left unsent,
/// then the title's fixed-function sets and those left unsent, from the
/// lists closed in the second, the share left unsent handed to the
/// extended panel while it shows.
fn state_sets(frames: u64) -> [f64; 4] {
    let [binds, binds_unsent] = crate::draw::sent::calls();
    let [fixed, fixed_unsent] = crate::list::record::fixed_calls();
    let per = |count: u64| {
        f64::from(u32::try_from(count).unwrap_or(u32::MAX))
            / f64::from(u32::try_from(frames.max(1)).unwrap_or(1))
    };
    let sets = [
        per(binds + binds_unsent),
        per(binds_unsent),
        per(fixed + fixed_unsent),
        per(fixed_unsent),
    ];
    super::overlay::states_second(sets[0] + sets[2], sets[1] + sets[3]);
    sets
}

/// The present age since the last take: the mean and the most
/// milliseconds from the title's present call until the work before it had
/// landed, handed to Ravana's panels too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds and presents are far below 2^52"
)]
fn present_age() -> (f64, f64) {
    let [summed, aged, oldest] = crate::list::flights::take_present_ages();
    let mean_ms = summed as f64 / 1000.0 / aged.max(1) as f64;
    let most_ms = oldest as f64 / 1000.0;
    if aged > 0 {
        super::overlay::ages_second(mean_ms, most_ms);
    }
    (mean_ms, most_ms)
}

/// Notes whether `second`, of `draws` draws a frame, drew the world, so
/// the frames presented from now on count as of play or are left out, and
/// says what held its slow frames and the lows it carries at a minute's
/// end.
fn lows_after(second: &Second, draws: f64) {
    PLAY.store(draws >= WORLD_DRAWS, Ordering::Relaxed);
    if let Some(slow) = &second.slow {
        slow.say();
    }
    if let Some(minute) = &second.lows {
        lows::say_minute(minute);
    }
}

/// Says the frame line of `second` at `fps`: its frame times with the
/// card's last reading, the present age, as `present_age` takes it, what
/// NVIDIA Reflex comes to, and how hard the game pages, as
/// `super::paging` reads it.
fn frames_line(second: &Second, fps: f64) {
    let times = &second.times;
    let card = super::card_state::told(super::card_state::latest());
    let (mean_ms, most_ms) = present_age();
    let (faults, reads) = super::paging::per_second();
    tracing::info!(
        target: "frame_times",
        frames = times.frames,
        fps = format_args!("{fps:.1}"),
        frame_ms_p50 = format_args!("{:.1}", times.median),
        frame_ms_p95 = format_args!("{:.1}", times.p95),
        frame_ms_p99 = format_args!("{:.1}", times.p99),
        frame_ms_max = format_args!("{:.1}", times.longest),
        over_50_ms = times.over_50,
        over_100_ms = times.over_100,
        gpu_mhz = %card.clock,
        gpu_memory_mhz = %card.memory_clock,
        gpu_pstate = %card.performance_state,
        gpu_busy_pct = %card.busy,
        gpu_c = %card.celsius,
        gpu_w = %card.watts,
        gpu_limit_w = %card.limit,
        gpu_held = %card.held,
        present_age_ms = format_args!("{mean_ms:.1}"),
        present_age_max_ms = format_args!("{most_ms:.1}"),
        reflex = crate::reflex::standing().name(),
        page_faults_per_s = %faults,
        hard_reads_per_s = %reads,
        "frames presented"
    );
}

/// Speaks `second`: its frame times and frame rate with the card's last
/// reading, what its submissions cost a frame and their preparing in
/// parts, handed to Ravana's panels too while one shows, then every other
/// part's line, and parks the caption of `window` (an address; 0 for
/// none). The frame line also gives the present age, as `present_age`
/// takes it, what NVIDIA Reflex comes to, whose own line follows the
/// upscaler's, and how hard the game pages, as `super::paging` reads it.
pub fn speak(second: &Second, window: usize) {
    let mut figures = FIGURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or_else(Figures::default, |source| source(second.presents));
    super::costs::take().fill(&mut figures, second.presents);
    let (fps, milliseconds) = (second.fps(), second.milliseconds());
    if super::overlay::showing() {
        super::overlay::second(&figures, milliseconds);
    }
    let sets = state_sets(second.presents);
    frames_line(second, fps);
    lows_after(second, figures.draws);
    tracing::info!(
        target: "host",
        ms_per_frame = format_args!("{milliseconds:.1}"),
        preparing_ms = format_args!("{:.1}", figures.preparing),
        copies_ms = format_args!("{:.1}", figures.copies.0),
        copies_mb = format_args!("{:.1}", figures.copies.1),
        textures_ms = format_args!("{:.1}", figures.textures.0),
        textures_mb = format_args!("{:.1}", figures.textures.1),
        card_ms = format_args!("{:.1}", figures.card),
        copy_back_ms = format_args!("{:.1}", figures.copying_back.0),
        copy_back_mb = format_args!("{:.1}", figures.copying_back.1),
        draws = format_args!("{:.0}", figures.draws),
        dropped = format_args!("{:.0}", figures.dropped.0),
        dropped_being_made = format_args!("{:.0}", figures.dropped.1),
        indirect = format_args!("{:.0}", figures.indirect),
        held_uploads_ms = format_args!("{:.1}", figures.held.0),
        held_signals_ms = format_args!("{:.1}", figures.held.1),
        held_pipelines_ms = format_args!("{:.1}", figures.held.2),
        bind_sets = format_args!("{:.0}", sets[0]),
        bind_sets_unsent = format_args!("{:.0}", sets[1]),
        fixed_sets = format_args!("{:.0}", sets[2]),
        fixed_sets_unsent = format_args!("{:.0}", sets[3]),
        "frame costs"
    );
    let ms = |part| figures.part(part);
    let swept = crate::resource::room::swept(second.presents);
    tracing::info!(
        target: "host",
        preparing_ms = format_args!("{:.1}", figures.preparing),
        sweep_ms = format_args!("{:.1}", ms(Part::Sweep)),
        sweeps = swept.sweeps,
        sweeps_brought_forward = swept.early,
        sweep_parts_ms = %swept.told(second.presents),
        watch_ask_ms = format_args!("{:.1}", ms(Part::WatchAsk)),
        refresh_ms = format_args!("{:.1}", ms(Part::Refresh)),
        title_copies_ms = format_args!("{:.1}", ms(Part::TitleCopies)),
        fills_ms = format_args!("{:.1}", ms(Part::Fills)),
        round_wait_ms = format_args!("{:.1}", ms(Part::RoundWait)),
        send_ms = format_args!("{:.1}", ms(Part::Send)),
        rehash_ms = format_args!("{:.1}", ms(Part::Rehash)),
        snapshots_ms = format_args!("{:.1}", ms(Part::Snapshots)),
        lead_ins_ms = format_args!("{:.1}", ms(Part::LeadIns)),
        remakes_ms = format_args!("{:.1}", ms(Part::Remakes)),
        flight_waits_ms = format_args!("{:.1}", ms(Part::FlightWaits)),
        clearing_ms = format_args!("{:.1}", ms(Part::Clearing)),
        plans_ms = format_args!("{:.1}", ms(Part::Plans)),
        ahead_ms = format_args!("{:.1}", ms(Part::Ahead)),
        queueing_ms = format_args!("{:.1}", ms(Part::Queueing)),
        other_ms = format_args!("{:.1}", figures.unparted()),
        "preparing per frame, the submitting thread"
    );
    crate::list::pending::tell_counts(second.presents);
    crate::upscale::line(second.presents);
    crate::reflex::line();
    let speakers = SPEAKERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for speaker in speakers {
        speaker(second.presents, second.long());
    }
    if window != 0 {
        caption::park(window, fps, milliseconds, figures.draws);
    }
}
