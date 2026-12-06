//! The warm going on while the game plays, with `RAVANA_WARM_SHIPPED=1`
//! unless `RAVANA_WARM_DURING_PLAY=0`: what the warm before play left of
//! the books the game's files give, the pack's graphics pipelines above
//! all, is built in the background, in play's order, by two processes of
//! the image at a time, each started below every other process the PC
//! runs and running on the efficiency cores at their lowest clocks, given
//! a few records at a time. None is given out while the game's frames fall
//! behind, and the processes end as the game does, their records left for
//! the next warm. Nothing is written during play: a book the warm before
//! play did not write waits for the next one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Result;
use ravana_core::Config;
use ravana_core::progress::{Progress, Spec};
use ravana_core::switches::{Flag, Rule};

use super::{
    ARCHIVE, BOOK_FOLDER, Card, Mode, Options, Order, Places, SAMPLER_ORDER, WORDS, Work,
    book_source, fingerprint, marks_of, pending_of, plans, shipped, stages,
};
use crate::run::Prepared;

/// Builds what the warm before play left while the game plays unless `0`.
static DURING_PLAY: Flag = Flag::new("RAVANA_WARM_DURING_PLAY", Rule::OnUnlessZero);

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

/// Starts the warm while `game` plays, as `config` and the switches say,
/// pausing while `behind` says the game's frames fall behind; none when
/// the switches leave it off.
pub(crate) fn start(
    config: &Config,
    game: &Prepared,
    behind: impl Fn() -> bool + Send + Sync + 'static,
) -> Option<During> {
    if !shipped::wanted() || !DURING_PLAY.on() {
        return None;
    }
    let quiet = Quiet {
        stop: Arc::new(AtomicBool::new(false)),
        behind: Arc::new(behind),
    };
    let (config, game, share) = (config.clone(), game.clone(), quiet.clone());
    let thread = std::thread::Builder::new()
        .name(String::from("ravana warm during play"))
        .spawn(move || {
            let _ = during(&config, &game, &share);
        })
        .ok()?;
    Some(During {
        quiet,
        thread: Some(thread),
    })
}

/// Builds what the warm before play left of the books the game's files
/// give for `game`, as `quiet` lets it.
///
/// # Errors
///
/// Returns an error when a mark cannot be written or the image cannot
/// build pipelines.
fn during(config: &Config, game: &Prepared, quiet: &Quiet) -> Result<()> {
    let archive = game.game_dir.join(ARCHIVE);
    let card = Card::preferred();
    let folder = config.cache_dir().join(BOOK_FOLDER);
    let translator = crate::translation::fingerprint_on(ravana_d3d::Gpu::new().ok().as_ref());
    let options = Options {
        mode: Mode::During,
        ..Options::default()
    };
    let shipped = plans(&folder, (game, &archive), (&translator, &card), options);
    let left = shipped
        .iter()
        .any(|plan| plan.current && !pending_of(plan, None).is_empty());
    if !left || quiet.stopped() {
        return Ok(());
    }
    let fingerprint = fingerprint(
        game,
        &translator,
        &book_source(&folder, SAMPLER_ORDER.on()),
        &card,
    );
    let (marks, (done, bad)) = marks_of(&folder, &fingerprint, false);
    let specs: Vec<Spec> = shipped.iter().map(|plan| plan.source.stage).collect();
    let (progress, _watch) = Progress::silent(WORDS, "", Vec::new(), &stages(&specs, false), 2);
    let lines = [progress.line(0), progress.line(1)];
    let places = Places::of(shipped.len(), false);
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
        places,
        quiet: Some(quiet.clone()),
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
