//! The warm going on while the game plays, on unless
//! `RAVANA_WARM_DURING_PLAY=0`: what the warm before play left, the rest of
//! the books the game's files give and then every record of the book of
//! created pipelines, is built in the background, earlier play's first and
//! the longest expected first among them, by one builder of the image on
//! two threads, started below every other process the PC runs and held to
//! the efficiency cores at their lowest clocks, given a record at a time.
//! On a laptop the processor and the card share one power budget, so none
//! is given out while the game is busy, loading, streaming hard, building
//! its own pipelines or missing its frames' pace, nor for five seconds
//! after, nor on battery; the builder is ended at once as the game ends, its
//! records left for the next warm. What it did is one line of the game's
//! log. Then, T8 F7, on an RTX card whose run keeps no host structures,
//! the RT cores' pipelines are built the same way ahead of their first
//! start, unless `RAVANA_WARM_RT_AHEAD=0`, and once nothing of them is left
//! their first start builds none. Nothing is written during play but marks
//! and keys: a book the warm before play did not write waits for the next
//! one.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use ravana_core::Config;
use ravana_core::graphics::RayTracing;
use ravana_core::progress::{Line, Progress, Spec};
use ravana_core::switches::{Flag, Rule};
use ravana_sys::power::PowerSource;

use super::{
    ARCHIVE, BOOK_FOLDER, BOOK_PIPELINES, Card, LINES, Mode, Options, Order, Places, SAMPLER_ORDER,
    WARMING, WORDS, Work, book_records, book_source, fingerprint, mark_rt_cores, marks_of, names,
    pending_of, plans, runtime_fingerprint, shipped, stages, structures_kept, taken_keys,
    with_runtime, with_structures,
};
use crate::run::Prepared;

/// Builds what the warm before play left while the game plays: unless `0`.
static DURING_PLAY: Flag = Flag::new("RAVANA_WARM_DURING_PLAY", Rule::OnUnlessZero);

/// Builds the RT cores' pipelines ahead of their first start while the
/// game plays: unless `0`.
static RT_AHEAD: Flag = Flag::new("RAVANA_WARM_RT_AHEAD", Rule::OnUnlessZero);

/// How long the game must stay calm before a record is given out.
const CALM: Duration = Duration::from_secs(5);

/// What a warm while the game plays shares with its workers: whether it is
/// to end, whether the game is busy now, and since when it has been calm.
#[derive(Clone)]
pub(super) struct Quiet {
    /// Set when the warm is to end at once.
    pub(super) stop: Arc<AtomicBool>,
    /// Whether the game is busy now: loading, streaming hard, building its
    /// own pipelines or missing its frames' pace.
    pub(super) busy: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Since when the game has been calm, on mains power.
    pub(super) calm: Arc<Mutex<Option<Instant>>>,
    /// Whether the PC's commit runs short, which ends the warm at once.
    pub(super) short: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Set when the PC's commit running short ended the warm.
    pub(super) commit_short: Arc<AtomicBool>,
}

impl std::fmt::Debug for Quiet {
    /// Whether it is to end.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Quiet")
            .field("stop", &self.stop.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Quiet {
    /// A share for a warm whose game is busy as `busy` says.
    pub(super) fn new(busy: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            busy,
            calm: Arc::new(Mutex::new(None)),
            short: Arc::new(|| false),
            commit_short: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The share, the PC's commit running short as `short` says ending the
    /// warm at once.
    pub(super) fn ended_when(mut self, short: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.short = short;
        self
    }

    /// Whether the warm is to end: ended, or the PC's commit running short,
    /// which ends it for good, its builders' memory given back at once.
    pub(super) fn stopped(&self) -> bool {
        if !self.stop.load(Ordering::Acquire) && (self.short)() {
            self.commit_short.store(true, Ordering::Release);
            self.stop.store(true, Ordering::Release);
        }
        self.stop.load(Ordering::Acquire)
    }

    /// Whether a record may be given out now: the game calm and the PC on
    /// mains power for five seconds in a row.
    pub(super) fn keeps_up(&self) -> bool {
        self.keeps_up_at(
            Instant::now(),
            ravana_sys::power::source() == PowerSource::Battery,
        )
    }

    /// Whether a record may be given out at `now`, on battery when
    /// `on_battery`: never while the game is busy or on battery, and only
    /// once it has been calm for [`CALM`].
    fn keeps_up_at(&self, now: Instant, on_battery: bool) -> bool {
        let mut calm = self.calm.lock().unwrap_or_else(PoisonError::into_inner);
        if on_battery || (self.busy)() {
            *calm = None;
            return false;
        }
        now.saturating_duration_since(*calm.get_or_insert(now)) >= CALM
    }
}

/// What a warm while the game played did, for the game's log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Played {
    /// Each book's label, its records ready and its records.
    pub(crate) books: Vec<(String, u64, u64)>,
    /// Whether the game's end ended it before it was done.
    pub(crate) cut: bool,
    /// Whether the PC's commit running short ended it.
    pub(crate) commit_short: bool,
    /// The most memory one of its builders committed.
    pub(crate) builders_peak: u64,
}

impl Played {
    /// Its line in the game's log: what it says and its fields.
    pub(crate) fn line(&self) -> (&'static str, Vec<(&'static str, String)>) {
        let books: Vec<String> = self
            .books
            .iter()
            .map(|(label, ready, total)| format!("{label} {ready}/{total}"))
            .collect();
        let left: u64 = self
            .books
            .iter()
            .map(|(_, ready, total)| total.saturating_sub(*ready))
            .sum();
        (
            "the warm while the game played",
            vec![
                ("books", books.join(", ")),
                ("left", left.to_string()),
                ("cut", self.cut.to_string()),
                ("commit_short", self.commit_short.to_string()),
                ("builders_peak_mib", (self.builders_peak >> 20).to_string()),
            ],
        )
    }
}

/// A warm going on while the game plays.
#[derive(Debug)]
pub(crate) struct During {
    /// Its workers' share.
    quiet: Quiet,
    /// Its thread, which tells what it did.
    thread: Option<JoinHandle<Played>>,
}

impl During {
    /// Ends it at once: its processes are ended and their records left for
    /// the next warm. What it did.
    pub(crate) fn stop(mut self) -> Played {
        self.quiet.stop.store(true, Ordering::Release);
        self.thread
            .take()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default()
    }
}

/// One way of ray tracing a warm while the game plays builds for: the
/// configuration its processes are given, its marks' translator
/// fingerprint, and whether it keeps host structures.
#[derive(Debug)]
struct Way {
    /// Ravana's configuration as the way's processes take it.
    config: Config,
    /// The translator's fingerprint as the way's marks take it.
    translator: String,
    /// Whether the way keeps host structures.
    structures: bool,
}

/// A warm ready to go on while the game plays: what it knows of the
/// game, the card and the translator, learnt before the game starts so that
/// nothing makes a device of its own while the game plays, and the ways of
/// ray tracing it builds for, in order: this run's, then the RT cores'.
#[derive(Debug)]
pub(crate) struct Ready {
    /// The game.
    game: Prepared,
    /// The card the pipelines are built on.
    card: Card,
    /// The fingerprint the runtime's translator gives.
    keyed: String,
    /// The ways it builds for, in order.
    ways: Vec<Way>,
}

impl Ready {
    /// Starts the warm while the game plays, giving nothing out while
    /// `busy` says the game is busy, and ending it at once, its builders'
    /// memory given back, once `short` says the PC's commit runs short.
    pub(crate) fn start(
        self,
        busy: impl Fn() -> bool + Send + Sync + 'static,
        short: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Option<During> {
        let quiet = Quiet::new(Arc::new(busy)).ended_when(Arc::new(short));
        let share = quiet.clone();
        let thread = std::thread::Builder::new()
            .name(String::from("ravana warm during play"))
            .spawn(move || {
                let mut played = during(&self, &share).unwrap_or_default();
                played.cut = share.stopped();
                played.commit_short = share.commit_short.load(Ordering::Acquire);
                played.builders_peak = super::builders::peak_commit();
                played
            })
            .ok()?;
        Some(During {
            quiet,
            thread: Some(thread),
        })
    }
}

/// The options of a warm while the game plays: every record of the book of
/// created pipelines, not only those earlier play asked for.
fn options() -> Options {
    Options {
        mode: Mode::During,
        all: true,
        ..Options::default()
    }
}

/// Readies the warm to go on while `game` plays, as `config` and the
/// switches say, before the game starts: for this run's way of ray
/// tracing, then, T8 F7, on an RTX card whose run keeps no host
/// structures, for the RT cores' way ahead of their first start, each when
/// the books the game's files give or the book of created pipelines have
/// records left in it; none when the switches leave it off or nothing is
/// left.
pub(crate) fn prepare(config: &Config, game: &Prepared) -> Option<Ready> {
    if !shipped::wanted() || !DURING_PLAY.on() {
        return None;
    }
    let card = Card::preferred();
    let plain = crate::translation::fingerprint_on(ravana_d3d::Gpu::new().ok().as_ref());
    let keyed = runtime_fingerprint(&plain);
    let kept = structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok());
    let this = Way {
        config: config.clone(),
        translator: with_runtime(with_structures(plain.clone(), kept), game),
        structures: kept,
    };
    let forced = std::env::var_os("RAVANA_RAY_TRACING").is_some();
    let rays =
        (RT_AHEAD.on() && rays_ahead(kept, crate::pc::Pc::look().rtx(), forced)).then(|| {
            let mut config = config.clone();
            config.graphics.ray_tracing = RayTracing::Hardware;
            Way {
                config,
                translator: with_runtime(with_structures(plain, true), game),
                structures: true,
            }
        });
    let ways: Vec<Way> = std::iter::once(this)
        .chain(rays)
        .filter(|way| left(way, game, &card))
        .collect();
    (!ways.is_empty()).then(|| Ready {
        game: game.clone(),
        card,
        keyed,
        ways,
    })
}

/// Whether the RT cores' pipelines are built ahead of their first start,
/// with `RAVANA_WARM_RT_AHEAD` on: on an RTX card, `rtx`, whose run keeps
/// no host structures, `kept`, unless Ravana's own environment sets the way
/// of ray tracing, `forced`, which the warm's processes would take in its
/// place.
pub(super) const fn rays_ahead(kept: bool, rtx: bool, forced: bool) -> bool {
    rtx && !kept && !forced
}

/// Whether `way` has records left of `game`'s books on `card`: of the
/// books the game's files give, or of the book of created pipelines.
fn left(way: &Way, game: &Prepared, card: &Card) -> bool {
    let folder = way.config.cache_dir().join(BOOK_FOLDER);
    let archive = game.game_dir.join(ARCHIVE);
    let shipped_left = plans(
        &folder,
        (game, &archive),
        (&way.translator, card),
        options(),
    )
    .iter()
    .any(|plan| plan.current && !pending_of(plan, None).is_empty());
    shipped_left || {
        let fingerprint = fingerprint(
            game,
            &way.translator,
            &book_source(SAMPLER_ORDER.on()),
            card,
        );
        let (_, (done, bad)) = marks_of(&folder, &fingerprint, false);
        let total = book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0);
        (0..total).any(|record| !done.contains(&record) && !bad.contains(&record))
    }
}

/// Builds what the warm before play left of the books the game's files
/// give, then every record left of the book of created pipelines, for the
/// game `ready` knows, as `quiet` lets it; what became of each book.
///
/// # Errors
///
/// Returns an error when a mark cannot be written or the image cannot
/// build pipelines.
fn during(ready: &Ready, quiet: &Quiet) -> Result<Played> {
    let mut played = Played::default();
    for way in &ready.ways {
        if quiet.stopped() {
            break;
        }
        let books = during_way(ready, way, quiet)?;
        let suffix = if way.structures { " rays" } else { "" };
        played.books.extend(
            books
                .into_iter()
                .map(|(label, ready, total)| (format!("{label}{suffix}"), ready, total)),
        );
    }
    Ok(played)
}

/// Builds what is left for `way` of the books the game's files give, then
/// of the book of created pipelines, for the game `ready` knows, as `quiet`
/// lets it; each book's label, records ready and records. A way keeping
/// host structures that leaves nothing marks the RT cores' pipelines built.
///
/// # Errors
///
/// Returns an error when a mark cannot be written or the image cannot
/// build pipelines.
fn during_way(ready: &Ready, way: &Way, quiet: &Quiet) -> Result<Vec<(String, u64, u64)>> {
    let (config, game, card, translator) = (&way.config, &ready.game, &ready.card, &way.translator);
    let archive = game.game_dir.join(ARCHIVE);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let options = options();
    let shipped = plans(&folder, (game, &archive), (translator, card), options);
    if quiet.stopped() {
        return Ok(Vec::new());
    }
    let fingerprint = fingerprint(game, translator, &book_source(SAMPLER_ORDER.on()), card);
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, false);
    let specs: Vec<Spec> = shipped.iter().map(|plan| plan.source.stage).collect();
    let (progress, _watch) = Progress::silent(WORDS, "", Vec::new(), &stages(&specs, false), LINES);
    let lines: [Arc<Line>; LINES] = std::array::from_fn(|place| progress.line(place));
    let places = Places::of(shipped.len(), false);
    let named = names::key_of(game, card, SAMPLER_ORDER.on());
    let asked = Order::read(&folder).asked;
    let work = Work {
        config,
        game,
        archive,
        fingerprint,
        folder: folder.clone(),
        marks,
        done,
        bad,
        options,
        shipped,
        asked,
        structures: way.structures,
        places,
        quiet: Some(quiet.clone()),
        together: false,
        set_aside: AtomicU64::new(0),
        planned_book: std::sync::OnceLock::new(),
        naming: names::wanted().then(|| names::Naming::read(&folder, &named)),
        keyed: ready.keyed.clone(),
        named,
        variants: AtomicU64::new(0),
    };
    let mut shipping = Vec::new();
    let mut taken = HashSet::new();
    for (place, plan) in (1..).zip(&work.shipped) {
        if quiet.stopped() {
            break;
        }
        if plan.current {
            shipping.push(work.ready_ship(plan, &progress.stage(place), &progress)?);
            taken.extend(taken_keys(plan, work.options, &work.asked));
        }
    }
    let booking = if quiet.stopped() {
        None
    } else {
        Some(work.ready_book(&progress, &taken)?)
    };
    let readies: Vec<_> = shipping
        .iter()
        .filter_map(|shipping| shipping.ready.as_ref())
        .chain(booking.as_ref().and_then(|booking| booking.ready.as_ref()))
        .collect();
    if !quiet.stopped() {
        work.build_ready(&progress, &readies, &lines)?;
    }
    let _ = std::fs::remove_file(folder.join(WARMING));
    work.keep_keys(&taken);
    let mut books = Vec::new();
    for shipping in shipping {
        let built = work.end_ship(shipping);
        books.push((built.label.to_owned(), built.ready, built.total));
    }
    if let Some(booking) = booking {
        let outcome = work.end_book(booking);
        books.push((String::from("created"), outcome.ready(), outcome.total));
    }
    let done =
        way.structures && !quiet.stopped() && books.iter().all(|(_, ready, total)| ready >= total);
    mark_rt_cores(done, &work.folder, &work.fingerprint);
    progress.clear();
    Ok(books)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{CALM, Played, Quiet, rays_ahead};

    /// T8 F7: the RT cores' pipelines are built ahead only on an RTX card, in
    /// a run keeping no host structures, and when Ravana's own environment
    /// leaves the way of ray tracing to the settings.
    #[test]
    fn builds_the_rt_cores_ahead_only_where_they_come_next() {
        assert!(rays_ahead(false, true, false));
        assert!(!rays_ahead(true, true, false));
        assert!(!rays_ahead(false, false, false));
        assert!(!rays_ahead(false, true, true));
    }

    /// A warm while the game plays gives nothing out while the game is busy
    /// or the PC is on battery, nor until the game has been calm for five
    /// seconds in a row, which busy time starts again; ended, it says so.
    #[test]
    fn gives_out_only_after_the_game_is_calm() {
        let busy = Arc::new(AtomicBool::new(true));
        let seen = Arc::clone(&busy);
        let quiet = Quiet::new(Arc::new(move || seen.load(Ordering::Relaxed)));
        let start = Instant::now();
        assert!(!quiet.keeps_up_at(start, false));
        busy.store(false, Ordering::Relaxed);
        assert!(!quiet.keeps_up_at(start, false));
        assert!(!quiet.keeps_up_at(start + CALM.saturating_sub(Duration::from_millis(1)), false));
        assert!(quiet.keeps_up_at(start + CALM, false));
        assert!(!quiet.keeps_up_at(start + CALM, true));
        assert!(!quiet.keeps_up_at(start + CALM * 2, false));
        assert!(quiet.keeps_up_at(start + CALM * 3, false));
        busy.store(true, Ordering::Relaxed);
        assert!(!quiet.keeps_up_at(start + CALM * 4, false));
        assert!(!quiet.stopped());
        quiet.stop.store(true, Ordering::Release);
        assert!(quiet.stopped());
    }

    /// The play warm's line in the game's log tells each book's records
    /// ready of its records, those left in all, and whether the game's end
    /// cut it short.
    #[test]
    fn tells_the_play_warm_in_one_line() {
        let played = Played {
            books: vec![
                (String::from("graphics"), 20_000, 25_450),
                (String::from("created"), 88_612, 88_612),
            ],
            cut: true,
            commit_short: true,
            builders_peak: 3 << 30,
        };
        let (said, fields) = played.line();
        assert_eq!(said, "the warm while the game played");
        assert_eq!(
            fields,
            [
                (
                    "books",
                    String::from("graphics 20000/25450, created 88612/88612")
                ),
                ("left", String::from("5450")),
                ("cut", String::from("true")),
                ("commit_short", String::from("true")),
                ("builders_peak_mib", String::from("3072")),
            ]
        );
    }

    /// The PC's commit running short ends the warm for good, and says so,
    /// though it recovers after.
    #[test]
    fn short_commit_ends_the_play_warm() {
        let short = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&short);
        let quiet = Quiet::new(Arc::new(|| false))
            .ended_when(Arc::new(move || seen.load(Ordering::Relaxed)));
        assert!(!quiet.stopped());
        short.store(true, Ordering::Relaxed);
        assert!(quiet.stopped());
        short.store(false, Ordering::Relaxed);
        assert!(quiet.stopped());
        assert!(quiet.commit_short.load(Ordering::Acquire));
    }
}
