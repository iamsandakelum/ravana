//! A commit Windows refuses the game for its commit limit, asked again,
//! `RAVANA_COMMIT_RETRY`. Windows refuses a commit while the page file it
//! grows has not grown yet, and gives it once it has: a session ended so,
//! Windows growing a page file set by hand from 32 GB to 48 GB. A call of
//! the game's for virtual memory, a block of its allocator, physical pages
//! or their commit through a view, refused with `ERROR_COMMITMENT_LIMIT`,
//! `ERROR_NOT_ENOUGH_MEMORY` or `ERROR_OUTOFMEMORY`, has Ravana give memory
//! back first, then waits and asks again: 20 ms, doubling to 500 ms, 12
//! asks within 10 s at most, before the call gets the failure it foresees.
//! The give-back runs on a thread of its own, which each ask waits for
//! 250 ms at most, one that ended within 250 ms serving the next ask too:
//! the card's side lets go of what nothing waits on
//! (`ravana_graphics::memory::relief`), Ravana's heap gives back all it
//! holds free, and so does the process heap. One line tells each refusal
//! asked again: what the give-backs let go meanwhile and whether an ask
//! was met. A refusal on a thread already asking one again, or on the
//! give-back's own, gets its failure at once.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_graphics::memory::relief;

use super::refused::Commit;

/// `RAVANA_COMMIT_RETRY`: `0` gives a commit refused for the commit limit
/// its failure at once.
static RETRY: Flag = Flag::new("RAVANA_COMMIT_RETRY", Rule::OnUnlessZero);

/// The Win32 errors of a commit refused for the commit limit:
/// `ERROR_COMMITMENT_LIMIT`, `ERROR_NOT_ENOUGH_MEMORY` and
/// `ERROR_OUTOFMEMORY`.
const SPENT: [u32; 3] = [1455, 8, 14];

/// `ERROR_NOT_ENOUGH_MEMORY`, for an allocator's refusal, which tells no
/// error of its own.
pub(crate) const NOT_ENOUGH_MEMORY: u32 = 8;

/// The most asks of a refusal, the first among them.
pub(crate) const ASKS: u32 = 12;

/// The longest a refusal is asked again for.
pub(crate) const MOST: Duration = Duration::from_secs(10);

/// The pause before the first ask again; it doubles with each ask.
const FIRST_PAUSE: Duration = Duration::from_millis(20);

/// The longest pause before an ask again.
const LONGEST_PAUSE: Duration = Duration::from_millis(500);

/// The longest an ask waits for the give-back it asked for.
const GIVE_WAIT: Duration = Duration::from_millis(250);

/// A give-back that ended this recently serves an ask too.
const GIVE_GAP: Duration = Duration::from_millis(250);

thread_local! {
    /// Whether this thread asks a refusal again now, or gives memory back:
    /// a refusal on it then gets its failure at once.
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

/// This thread asking again, until dropped.
#[derive(Debug)]
struct Asking;

impl Asking {
    /// Marks this thread as asking again.
    fn begin() -> Self {
        ASKING.set(true);
        Self
    }
}

impl Drop for Asking {
    /// Marks this thread as asking no more.
    fn drop(&mut self) {
        ASKING.set(false);
    }
}

/// What give-backs let go: how many ran, and what the card's side let go
/// in them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Given {
    /// Give-backs.
    times: u64,
    /// What the card's side let go.
    card: relief::Given,
}

impl Given {
    /// What was let go since `before`.
    fn since(self, before: Self) -> Self {
        let (now, then) = (self.card, before.card);
        Self {
            times: self.times.saturating_sub(before.times),
            card: relief::Given {
                scratch: now.scratch.saturating_sub(then.scratch),
                uploads: now.uploads.saturating_sub(then.uploads),
                lists: now.lists.saturating_sub(then.lists),
                snapshots: now.snapshots.saturating_sub(then.snapshots),
            },
        }
    }
}

/// What the give-backs let go since the start, in [`Given`]'s order:
/// give-backs, bytes of scratch, bytes of uploads, lists, bytes of
/// snapshot buffers.
static GIVEN: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// What the give-backs let go since the start.
fn given() -> Given {
    let [times, scratch, uploads, lists, snapshots] =
        GIVEN.each_ref().map(|count| count.load(Ordering::Relaxed));
    Given {
        times,
        card: relief::Given {
            scratch,
            uploads,
            lists,
            snapshots,
        },
    }
}

/// Counts a give-back in which the card's side let `card` go.
fn count_given(card: relief::Given) {
    let values = [1, card.scratch, card.uploads, card.lists, card.snapshots];
    for (count, value) in GIVEN.iter().zip(values) {
        count.fetch_add(value, Ordering::Relaxed);
    }
}

/// The give-backs asked for and done, and when the last one ended.
#[derive(Debug)]
struct Giver {
    /// Give-backs asked for.
    asked: u64,
    /// Give-backs done.
    done: u64,
    /// When the last one ended; none before the first.
    ended: Option<Instant>,
}

/// The give-backs' state.
static GIVER: Mutex<Giver> = Mutex::new(Giver {
    asked: 0,
    done: 0,
    ended: None,
});

/// Wakes the give-back's thread for a give-back asked for.
static WAKE: Condvar = Condvar::new();

/// Tells the asks waiting that a give-back is done.
static DONE: Condvar = Condvar::new();

/// Whether the give-back's thread runs, started the first time it is
/// needed.
static RUNS: OnceLock<bool> = OnceLock::new();

/// The give-backs' state, held.
fn giver() -> MutexGuard<'static, Giver> {
    GIVER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether Win32 error `code` refuses a commit for the commit limit.
pub(crate) fn spent(code: u32) -> bool {
    SPENT.contains(&code)
}

/// The pause before ask again number `ask`, from 1: 20 ms, doubling, at
/// most 500 ms.
pub(crate) fn pause(ask: u32) -> Duration {
    FIRST_PAUSE
        .saturating_mul(1 << ask.saturating_sub(1).min(5))
        .min(LONGEST_PAUSE)
}

/// Asks `once` again after its refusal `first`, `give` given each ask
/// again's number first, until it is met, it fails for another reason than
/// the commit limit, [`ASKS`] asks were made in all or `elapsed` reaches
/// [`MOST`]: the last answer, and the asks made, the first among them.
/// `code_of` reads a failure's Win32 error.
pub(crate) fn again<T, E>(
    once: &mut impl FnMut() -> Result<T, E>,
    code_of: impl Fn(&E) -> u32,
    first: E,
    mut give: impl FnMut(u32),
    mut elapsed: impl FnMut() -> Duration,
) -> (Result<T, E>, u32) {
    let (mut last, mut asks) = (first, 1);
    while asks < ASKS && elapsed() < MOST {
        give(asks);
        asks += 1;
        match once() {
            Ok(value) => return (Ok(value), asks),
            Err(error) if spent(code_of(&error)) => last = error,
            Err(error) => return (Err(error), asks),
        }
    }
    (Err(last), asks)
}

/// `once`, a call for `bytes` of `what`, asked again after a refusal for
/// the commit limit, Ravana giving memory back before each ask, unless
/// `RAVANA_COMMIT_RETRY=0`: its answer. `code_of` reads a failure's Win32
/// error.
///
/// # Errors
///
/// The call's last failure.
pub(crate) fn asked<T, E>(
    what: Commit,
    bytes: usize,
    code_of: impl Fn(&E) -> u32,
    once: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    asked_as(RETRY.on(), what, bytes, code_of, once)
}

/// [`asked`], asking again only when `retry`, and never on a thread asking
/// already or giving memory back.
///
/// # Errors
///
/// The call's last failure.
pub(crate) fn asked_as<T, E>(
    retry: bool,
    what: Commit,
    bytes: usize,
    code_of: impl Fn(&E) -> u32,
    mut once: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let first = match once() {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    let code = code_of(&first);
    if !retry || !spent(code) || ASKING.get() {
        return Err(first);
    }
    let _asking = Asking::begin();
    let began = Instant::now();
    let before = given();
    let (answer, asks) = again(
        &mut once,
        &code_of,
        first,
        |ask| {
            give_back();
            std::thread::sleep(pause(ask));
        },
        || began.elapsed(),
    );
    tell(&Episode {
        what,
        bytes,
        code,
        asks,
        waited: began.elapsed(),
        last: answer.as_ref().err().map(&code_of),
        given: given().since(before),
    });
    answer
}

/// Starts the give-back's thread the first time; whether it runs.
fn runs() -> bool {
    *RUNS.get_or_init(|| {
        let started = std::thread::Builder::new()
            .name("ravana-give-back".into())
            .spawn(serve);
        if let Err(error) = &started {
            tracing::warn!(target: "xmem", %error, "no thread to give memory back for refused commits: they are asked again without");
        }
        started.is_ok()
    })
}

/// The give-back's thread: each give-back asked for, in turn, its own
/// refusals given their failure at once.
fn serve() {
    let _asking = Asking::begin();
    loop {
        let target = {
            let mut state = giver();
            while state.asked == state.done {
                state = WAKE.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            state.asked
        };
        count_given(relief::give());
        crate::loader::heap_give_back();
        let _ = ravana_sys::heap::compact();
        let mut state = giver();
        state.done = target;
        state.ended = Some(Instant::now());
        DONE.notify_all();
    }
}

/// Asks for a give-back, unless one ended within 250 ms, and waits up to
/// 250 ms for it to be done.
fn give_back() {
    if !runs() {
        return;
    }
    let target = {
        let mut state = giver();
        if state.asked == state.done {
            if state.ended.is_some_and(|ended| ended.elapsed() < GIVE_GAP) {
                return;
            }
            state.asked += 1;
            WAKE.notify_one();
        }
        state.asked
    };
    let state = giver();
    drop(
        DONE.wait_timeout_while(state, GIVE_WAIT, |state| state.done < target)
            .unwrap_or_else(PoisonError::into_inner),
    );
}

/// A refusal asked again.
#[derive(Debug)]
struct Episode {
    /// What the call was for.
    what: Commit,
    /// The bytes it asked for.
    bytes: usize,
    /// The Win32 error of its first refusal.
    code: u32,
    /// The asks made, the first among them.
    asks: u32,
    /// How long it was asked for.
    waited: Duration,
    /// The Win32 error of its last failure; none when an ask was met.
    last: Option<u32>,
    /// What the give-backs let go meanwhile.
    given: Given,
}

/// Tells `episode` on one line, with the PC's commit and the process's
/// private bytes as it ends: a warning when an ask was met, an error when
/// the call gets its failure.
fn tell(episode: &Episode) {
    let (commit, limit) = ravana_sys::memory::status().map_or((0, 0), |status| {
        (
            status.commit_limit.saturating_sub(status.commit_available),
            status.commit_limit,
        )
    });
    let private = ravana_sys::memory::process().private;
    let waited_ms = u64::try_from(episode.waited.as_millis()).unwrap_or(u64::MAX);
    let (what, bytes, code, asks) = (
        episode.what.words(),
        episode.bytes,
        episode.code,
        episode.asks,
    );
    let (give_backs, card) = (episode.given.times, episode.given.card);
    match episode.last {
        None => {
            tracing::warn!(target: "xmem", what, bytes, code, asks, waited_ms, give_backs, scratch_mib = card.scratch >> 20, uploads_mib = card.uploads >> 20, lists = card.lists, snapshots_mib = card.snapshots >> 20, pc_commit_mib = commit >> 20, pc_limit_mib = limit >> 20, private_mib = private >> 20, "a commit Windows refused for its commit limit was met, asked again after Ravana gave memory back (RAVANA_COMMIT_RETRY)");
        }
        Some(last) => {
            tracing::error!(target: "xmem", what, bytes, code, last, asks, waited_ms, give_backs, scratch_mib = card.scratch >> 20, uploads_mib = card.uploads >> 20, lists = card.lists, snapshots_mib = card.snapshots >> 20, pc_commit_mib = commit >> 20, pc_limit_mib = limit >> 20, private_mib = private >> 20, "a commit Windows refused for its commit limit was still refused, asked again after Ravana gave memory back: the game gets the failure (RAVANA_COMMIT_RETRY)");
        }
    }
}
