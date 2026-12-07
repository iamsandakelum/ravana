//! The warm going on while the game plays, only with
//! `RAVANA_WARM_DURING_PLAY=1`: what the warm before play left of
//! the books the game's files give, the pack's graphics pipelines above
//! all, is built in the background, in play's order, by two processes of
//! the image at a time, each started below every other process the PC
//! runs and running on the efficiency cores at their lowest clocks, given
//! a few records at a time. None is given out while the game's frames fall
//! behind, and the processes end as the game does, their records left for
//! the next warm. Nothing is written during play: a book the warm before
//! play did not write waits for the next one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Result;
use ravana_core::Config;
use ravana_core::progress::{Progress, Spec};
use ravana_core::switches::{Flag, Rule};

use super::{
    ARCHIVE, BOOK_FOLDER, Card, Mode, Options, Order, Places, SAMPLER_ORDER, WORDS, Work,
    book_source, fingerprint, marks_of, names, pending_of, plans, shipped, stages, structures_kept,
    with_runtime, with_structures,
};
use crate::run::Prepared;

/// Builds what the warm before play left while the game plays: only with
/// `1`.
static DURING_PLAY: Flag = Flag::new("RAVANA_WARM_DURING_PLAY", Rule::OnlyIfOne);

/// The processes building at once while the game plays.
pub(super) const JOBS: usize = 2;

/// How often a paused warm looks again whether the game's frames keep up.
pub(super) const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// What a warm while the game plays shares with its workers: whether it is
/// to end, and whether the game's frames fall behind now.
#[derive(Clone)]
pub(super) struct Quiet {
    /// Set when the warm is to end at once.
    pub(super) stop: Arc<AtomicBool>,
    /// Whether the game's frames fall behind now.
    pub(super) behind: Arc<dyn Fn() -> bool + Send + Sync>,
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
    /// Whether the warm is to end.
    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Waits while the game's frames fall behind; whether the warm may go
    /// on, not having been ended meanwhile.
    pub(super) fn wait_for_frames(&self) -> bool {
        while !self.stopped() && (self.behind)() {
            std::thread::sleep(LOOK_AGAIN);
        }
        !self.stopped()
    }
}

/// A warm going on while the game plays.
#[derive(Debug)]
pub(crate) struct During {
    /// Its workers' share.
    quiet: Quiet,
    /// Its thread.
    thread: Option<JoinHandle<()>>,
}

impl During {
    /// Ends it at once: its processes are ended and their records left for
    /// the next warm.
    pub(crate) fn stop(mut self) {
        self.quiet.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
}

impl Ready {
    /// Starts the warm while the game plays, pausing while `behind` says
    /// the game's frames fall behind.
    pub(crate) fn start(self, behind: impl Fn() -> bool + Send + Sync + 'static) -> Option<During> {
        let quiet = Quiet {
            stop: Arc::new(AtomicBool::new(false)),
            behind: Arc::new(behind),
        };
        let share = quiet.clone();
        let thread = std::thread::Builder::new()
            .name(String::from("ravana warm during play"))
            .spawn(move || {
                let _ = during(&self, &share);
            })
            .ok()?;
        Some(During {
            quiet,
            thread: Some(thread),
        })
    }
}

/// Readies the warm to go on while `game` plays, as `config` and the
/// switches say, before the game starts; none when the switches leave it
/// off or the warm before play left nothing of the books the game's files
/// give.
pub(crate) fn prepare(config: &Config, game: &Prepared) -> Option<Ready> {
    if !shipped::wanted() || !DURING_PLAY.on() {
        return None;
    }
    let card = Card::preferred();
    let translator = crate::translation::fingerprint_on(ravana_d3d::Gpu::new().ok().as_ref());
    let kept = structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok());
    let translator = with_runtime(with_structures(translator, kept), game);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let archive = game.game_dir.join(ARCHIVE);
    let options = Options {
        mode: Mode::During,
        ..Options::default()
    };
    let left = plans(&folder, (game, &archive), (&translator, &card), options)
        .iter()
        .any(|plan| plan.current && !pending_of(plan, None).is_empty());
    left.then(|| Ready {
        config: config.clone(),
        game: game.clone(),
        card,
        translator,
    })
}

/// Builds what the warm before play left of the books the game's files
/// give for the game `ready` knows, as `quiet` lets it.
///
/// # Errors
///
/// Returns an error when a mark cannot be written or the image cannot
/// build pipelines.
fn during(ready: &Ready, quiet: &Quiet) -> Result<()> {
    let (config, game, card, translator) =
        (&ready.config, &ready.game, &ready.card, &ready.translator);
    let archive = game.game_dir.join(ARCHIVE);
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let options = Options {
        mode: Mode::During,
        ..Options::default()
    };
    let shipped = plans(&folder, (game, &archive), (translator, card), options);
    if quiet.stopped() {
        return Ok(());
    }
    let fingerprint = fingerprint(game, translator, &book_source(SAMPLER_ORDER.on()), card);
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, false);
    let specs: Vec<Spec> = shipped.iter().map(|plan| plan.source.stage).collect();
    let (progress, _watch) = Progress::silent(WORDS, "", Vec::new(), &stages(&specs, false), 2);
    let lines = [progress.line(0), progress.line(1)];
    let places = Places::of(shipped.len(), false);
    let named = names::key_of(game, card, SAMPLER_ORDER.on());
    let work = Work {
        config,
        game,
        archive,
        fingerprint,
        folder: folder.clone(),
        marks,
        done,
        bad,
        jobs: JOBS,
        options,
        shipped,
        asked: Order::read(&folder).asked,
        structures: structures_kept(config.graphics.ray_tracing, |name| std::env::var(name).ok()),
        places,
        quiet: Some(quiet.clone()),
        together: false,
        set_aside: AtomicU64::new(0),
        planned_book: std::sync::OnceLock::new(),
        naming: names::wanted().then(|| names::Naming::read(&folder, &named)),
        named,
    };
    for (place, plan) in (1..).zip(&work.shipped) {
        if quiet.stopped() {
            break;
        }
        if plan.current {
            work.ship(plan, &progress.stage(place), &progress, &lines)?;
        }
    }
    progress.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::Quiet;

    /// A warm while the game plays waits as long as the frames fall behind
    /// and goes on once they keep up; ended, it does not go on.
    #[test]
    fn waits_while_the_frames_fall_behind() {
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&looks);
        let quiet = Quiet {
            stop: Arc::new(AtomicBool::new(false)),
            behind: Arc::new(move || counted.fetch_add(1, Ordering::Relaxed) < 2),
        };
        assert!(quiet.wait_for_frames());
        assert_eq!(looks.load(Ordering::Relaxed), 3);
        quiet.stop.store(true, Ordering::Release);
        assert!(!quiet.wait_for_frames());
        assert!(quiet.stopped());
    }
}
