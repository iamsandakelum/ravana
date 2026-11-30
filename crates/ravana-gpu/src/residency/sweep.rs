//! Letting PC textures go. A texture whose views now show the guard goes
//! once the GPU has passed the work submitted until then. A filled texture
//! whose first held page has been unmapped for six seconds, and that no
//! view or copy used for as long, was streamed out by the game: it goes,
//! and comes back when its memory does. When the card stays over its
//! budget, textures go until what Ravana holds is back a twentieth of the
//! budget under the line: first those whose memory is unmapped, then those
//! in the emptiest blocks, as only empty blocks give memory back, the least
//! lately used first.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::residence::{Residence, Why};
use crate::texture::HostTexture;
use crate::timeline::Stamp;

/// Milliseconds a texture's memory stays unmapped, and the texture unused,
/// before it goes.
pub(super) const STREAMED_MS: u64 = 6000;

/// Residences looked at per sweep.
const LOOKS: usize = 8192;

/// Milliseconds apart two samples over the budget must be for textures to
/// go to make room.
const OVER_MS: u64 = 250;

/// The most bytes let go to make room in one sweep.
const MOST_PER_SWEEP: u64 = 768 << 20;

/// Milliseconds between reports of textures let go to make room.
const REPORT_MS: u64 = 5000;

/// Textures let go, with the work the GPU passes before they may go.
static RETIRED: Mutex<Vec<(Vec<Arc<HostTexture>>, Stamp)>> = Mutex::new(Vec::new());

/// Residences that hold PC textures, and where the sweep goes on from.
static LISTED: Mutex<(Vec<Weak<Residence>>, usize)> = Mutex::new((Vec::new(), 0));

/// When the card was first seen over its budget in a row of samples, in
/// milliseconds plus 1; 0 while it is not.
static OVER_SINCE: AtomicU64 = AtomicU64::new(0);

/// When textures let go to make room were last reported, in milliseconds
/// plus 1.
static REPORTED: AtomicU64 = AtomicU64::new(0);

/// Textures retired, and their bytes, since the start.
static RETIRED_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Lets `textures` go once the GPU has passed `stamp`.
pub(crate) fn retire(textures: Vec<Arc<HostTexture>>, stamp: Stamp) {
    if textures.is_empty() {
        return;
    }
    RETIRED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((textures, stamp));
}

/// Lets go of the textures whose stamp the GPU has passed, outside the
/// lock; whether any are left waiting.
pub(super) fn retire_passed() -> bool {
    let passed: Vec<(Vec<Arc<HostTexture>>, Stamp)> = {
        let mut retired = RETIRED.lock().unwrap_or_else(PoisonError::into_inner);
        let (passed, waiting) = std::mem::take(&mut *retired)
            .into_iter()
            .partition(|(_, stamp)| stamp.passed());
        *retired = waiting;
        passed
    };
    for (textures, _) in &passed {
        RETIRED_COUNTS[0].fetch_add(textures.len() as u64, Ordering::Relaxed);
        RETIRED_COUNTS[1].fetch_add(
            textures.iter().map(|texture| texture.bytes()).sum(),
            Ordering::Relaxed,
        );
    }
    drop(passed);
    !RETIRED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
}

/// Textures retired and their bytes so far.
pub(super) fn retired() -> [u64; 2] {
    RETIRED_COUNTS
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// Lists `residence`, which now holds PC textures, for the sweep.
pub(super) fn list(residence: &Arc<Residence>) {
    LISTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .push(Arc::downgrade(residence));
}

/// The next residences to look at, at most `count`, the sweep's place
/// moved on past them and those gone dropped from the list. No residence's
/// lock is taken under the list's: they take the list's under theirs.
fn next(count: usize) -> Vec<Arc<Residence>> {
    let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    let (all, at) = &mut *listed;
    let mut taken = Vec::new();
    let mut looked = 0;
    while looked < count && !all.is_empty() {
        if *at >= all.len() {
            *at = 0;
        }
        if let Some(residence) = all[*at].upgrade() {
            taken.push(residence);
            *at += 1;
        } else {
            all.swap_remove(*at);
        }
        looked += 1;
    }
    taken
}

/// Every residence listed.
fn every() -> Vec<Arc<Residence>> {
    LISTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .iter()
        .filter_map(Weak::upgrade)
        .collect()
}

/// One sweep at `now` milliseconds: lets streamed-out textures go, and
/// textures to make room while the card has been over its budget for
/// [`OVER_MS`]. Whether the card is over its budget.
pub(super) fn sweep(now: u64) -> bool {
    for residence in next(LOOKS) {
        if residence.streamed_out(now) {
            residence.evict(Why::Unmapped, now);
        }
    }
    let card = crate::budget::card();
    let over = card.budget > 0 && card.used > card.budget;
    if !over {
        OVER_SINCE.store(0, Ordering::Relaxed);
        return false;
    }
    let since = OVER_SINCE.load(Ordering::Relaxed);
    if since == 0 {
        OVER_SINCE.store(now + 1, Ordering::Relaxed);
        return true;
    }
    if now + 1 < since + OVER_MS {
        return true;
    }
    make_room(now, card.budget);
    true
}

/// Lets textures go until what Ravana holds is a twentieth of the budget
/// `budget` under the line, at most [`MOST_PER_SWEEP`]: those whose memory
/// is unmapped first, then those in the emptiest blocks, the least lately
/// used first.
fn make_room(now: u64, budget: u64) {
    let figures = super::room::figures();
    let goal = super::room::line(budget).saturating_sub(budget / 20);
    let mut excess = figures.held.saturating_sub(goal).min(MOST_PER_SWEEP);
    if excess == 0 {
        return;
    }
    let free = crate::vram::free_by_block();
    let mut victims: Vec<(bool, u64, u64, Arc<Residence>)> = every()
        .into_iter()
        .filter_map(|residence| {
            let look = residence.victim(now)?;
            let block_free = look
                .block
                .and_then(|block| free.get(block).copied())
                .unwrap_or(crate::vram::BLOCK);
            Some((!look.unmapped, u64::MAX - block_free, look.used, residence))
        })
        .collect();
    victims.sort_by_key(|&(mapped, fullness, used, _)| (mapped, fullness, used));
    let mut evicted = 0_u64;
    let mut textures = 0_u64;
    for (_, _, _, residence) in victims {
        if excess == 0 {
            break;
        }
        let bytes = residence.evict(Why::Room, now);
        if bytes > 0 {
            textures += 1;
            evicted += bytes;
            excess = excess.saturating_sub(bytes);
        }
    }
    let reported = REPORTED.load(Ordering::Relaxed);
    if evicted > 0 && (reported == 0 || now + 1 >= reported + REPORT_MS) {
        REPORTED.store(now + 1, Ordering::Relaxed);
        tracing::warn!(
            target: "d3d12",
            textures,
            mib = evicted >> 20,
            held_mib = figures.held >> 20,
            goal_mib = goal >> 20,
            memory = crate::pressure::figures(),
            "the card went over its budget: textures sent to the guard"
        );
    }
}
