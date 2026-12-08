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
//! log. Nothing is written during play but marks: a book the warm before
//! play did not write waits for the next one.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use ravana_core::Config;
use ravana_core::progress::{Progress, Spec};
use ravana_core::switches::{Flag, Rule};
use ravana_sys::power::PowerSource;

use super::{
    ARCHIVE, BOOK_FOLDER, BOOK_PIPELINES, Card, Mode, Options, Order, Places, SAMPLER_ORDER,
    WARMING, WORDS, Work, book_records, book_source, fingerprint, marks_of, names, pending_of,
    plans, runtime_fingerprint, shipped, stages, structures_kept, taken_keys, with_runtime,
    with_structures,
};
use crate::run::Prepared;

/// Builds what the warm before play left while the game plays: unless `0`.
static DURING_PLAY: Flag = Flag::new("RAVANA_WARM_DURING_PLAY", Rule::OnUnlessZero);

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
        }
    }

    /// Whether the warm is to end.
    pub(super) fn stopped(&self) -> bool {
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
    pub(crate) books: Vec<(&'static str, u64, u64)>,
    /// Whether the game's end ended it before it was done.
    pub(crate) cut: bool,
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

/// A warm ready to go on while the game plays: what it knows of the
/// game, the card and the translator, learnt before the game starts so that
/// nothing makes a device of its own while the game plays.
#[derive(Debug)]
pub(crate) struct Ready {
    /// Ravana's configuration.
    config: Config,
    /// The game.
    game: Prepared,
    /// The card the pipelines are built on.
    card: Card,
    /// The translator's fingerprint for the card.
    translator: String,
    /// The fingerprint the runtime's translator gives.
    keyed: String,
}

impl Ready {
    /// Starts the warm while the game plays, giving nothing out while
    /// `busy` says the game is busy.
    pub(crate) fn start(self, busy: impl Fn() -> bool + Send + Sync + 'static) -> Option<During> {
        let quiet = Quiet::new(Arc::new(busy));
        let share = quiet.clone();
        let thread = std::thread::Builder::new()
            .name(String::from("ravana warm during play"))
            .spawn(move || {
                let mut played = during(&self, &share).unwrap_or_default();
                played.cut = share.stopped();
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
/// switches say, before the game starts; none when the switches leave it
/// off or the warm before play left nothing of the books the game's files
/// give nor of the book of created pipelines.
pub(crate) fn prepare(config: &Config, game: &Prepared) -> Option<Ready> {
    if !shipped::wanted() || !DURING_PLAY.on() {
        return None;
    }
    let card = Card::preferred();
    let translator = crate::translation::fingerprint_on(ravana_d3d::Gpu::new().ok().as_ref());
    let keyed = runtime_fingerprint(&translator);
    let kept = structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok());
    let translator = with_runtime(with_structures(translator, kept), game);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let archive = game.game_dir.join(ARCHIVE);
    let shipped_left = plans(&folder, (game, &archive), (&translator, &card), options())
        .iter()
        .any(|plan| plan.current && !pending_of(plan, None).is_empty());
    let book_left = || {
        let fingerprint = fingerprint(game, &translator, &book_source(SAMPLER_ORDER.on()), &card);
        let (_, (done, bad)) = marks_of(&folder, &fingerprint, false);
        let total = book_records(&folder.join(BOOK_PIPELINES)).unwrap_or(0);
        (0..total).any(|record| !done.contains(&record) && !bad.contains(&record))
    };
    (shipped_left || book_left()).then(|| Ready {
        config: config.clone(),
        game: game.clone(),
        card,
        translator,
        keyed,
    })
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
    let (config, game, card, translator) =
        (&ready.config, &ready.game, &ready.card, &ready.translator);
    let archive = game.game_dir.join(ARCHIVE);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let options = options();
    let shipped = plans(&folder, (game, &archive), (translator, card), options);
    if quiet.stopped() {
        return Ok(Played::default());
    }
    let fingerprint = fingerprint(game, translator, &book_source(SAMPLER_ORDER.on()), card);
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, false);
    let specs: Vec<Spec> = shipped.iter().map(|plan| plan.source.stage).collect();
    let (progress, _watch) = Progress::silent(WORDS, "", Vec::new(), &stages(&specs, false), 2);
    let lines = [progress.line(0), progress.line(1)];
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
        structures: structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok()),
        places,
        quiet: Some(quiet.clone()),
        together: false,
        set_aside: AtomicU64::new(0),
        planned_book: std::sync::OnceLock::new(),
        naming: names::wanted().then(|| names::Naming::read(&folder, &named)),
        keyed: ready.keyed.clone(),
        named,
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
        work.build_ready(&readies, &lines)?;
    }
    let _ = std::fs::remove_file(folder.join(WARMING));
    work.keep_keys(&taken);
    let mut played = Played::default();
    for shipping in shipping {
        let built = work.end_ship(shipping);
        played.books.push((built.label, built.ready, built.total));
    }
    if let Some(booking) = booking {
        let outcome = work.end_book(booking);
        played
            .books
            .push(("created", outcome.ready(), outcome.total));
    }
    progress.clear();
    Ok(played)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{CALM, Played, Quiet};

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
            books: vec![("graphics", 20_000, 25_450), ("created", 88_612, 88_612)],
            cut: true,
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
            ]
        );
    }
}
