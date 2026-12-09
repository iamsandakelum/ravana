//! The textures of level drops made ahead of the drain. A change that drops
//! levels reads nothing: it completes inside the title's call that issued it,
//! its kept levels queued for a copy on the card, and its texture used to be
//! made later by the drain on the submitting thread, or by a slot made of
//! the token's newest texture. Unless `RAVANA_DROPS_AHEAD=0` such a texture
//! is handed to a thread of Ravana's own, `ravana-drops`, which makes it
//! while the card has room, so the drain only records the copy, as the
//! worker that detiled an upgrade's levels makes that texture. One thread
//! makes them all, as many makers at once would meet on the memory's
//! locks, from a queue of 256 at most: one past that, or one the card has
//! no room for, is left to the drain as before, and a host with no memory
//! for one leaves it to be asked again rather than refused for good. Each
//! second the line of tokens tells the drops made so and those left.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};

use ravana_core::switches::{Flag, Rule};

use super::detile::Levels;

/// `RAVANA_DROPS_AHEAD`, on unless `0`: the texture a level drop goes into
/// is made by the drops' thread rather than by the drain.
static DROPS_AHEAD: Flag = Flag::new("RAVANA_DROPS_AHEAD", Rule::OnUnlessZero);

/// The most drops waiting for the thread.
const MOST: usize = 256;

/// The drops waiting for the thread, oldest first.
static WAITING: Mutex<VecDeque<Weak<Levels>>> = Mutex::new(VecDeque::new());

/// Rung as a drop is queued.
static QUEUED: Condvar = Condvar::new();

/// Since the start: the drops' textures made by the thread, and those
/// left to the drain, the queue full, the card with no room or the host
/// with no memory for them.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What [`COUNTS`] held when the line last took them.
static TAKEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether drops' textures are made ahead, as `RAVANA_DROPS_AHEAD` says.
pub(super) fn switched_on() -> bool {
    DROPS_AHEAD.on()
}

/// Hands `levels`, a level drop's texture, to the drops' thread, started
/// the first time; left to the drain, counted, while the queue is full or
/// the thread could not start.
pub(super) fn make_ahead(levels: &Arc<Levels>) {
    if levels.made().is_some() {
        return;
    }
    if !started() {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if waiting.len() >= MOST {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        return;
    }
    waiting.push_back(Arc::downgrade(levels));
    drop(waiting);
    QUEUED.notify_one();
}

/// Whether the drops' thread runs, started now the first time.
fn started() -> bool {
    static THREAD: OnceLock<bool> = OnceLock::new();
    *THREAD.get_or_init(|| {
        std::thread::Builder::new()
            .name(String::from("ravana-drops"))
            .spawn(work)
            .is_ok()
    })
}

/// The drops' thread: makes each drop's texture queued, oldest first, while
/// the card has room and a host is there, a texture let go meanwhile or
/// made by the drain skipped.
fn work() {
    loop {
        let next = {
            let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(next) = waiting.pop_front() {
                    break next;
                }
                waiting = QUEUED.wait(waiting).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if let Some(levels) = next.upgrade() {
            make(&levels);
        }
    }
}

/// Makes `levels`' texture unless it is made: counted as made ahead, or as
/// left to the drain when the card has no room or the host no memory.
fn make(levels: &Levels) {
    if levels.made().is_some() {
        return;
    }
    let made = crate::resource::room::has_room()
        && crate::host::made().is_some_and(|host| levels.try_texture(host).is_some());
    let index = usize::from(!made);
    if let Some(count) = COUNTS.get(index) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// The drops' textures made ahead and those left to the drain since the
/// line last took them, taken.
pub(super) fn take_second() -> [u64; 2] {
    std::array::from_fn(|index| {
        let now = COUNTS[index].load(Ordering::Relaxed);
        now.saturating_sub(TAKEN[index].swap(now, Ordering::Relaxed))
    })
}

/// The drops' textures made ahead and those left to the drain since the
/// start.
pub fn counts() -> [u64; 2] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}
