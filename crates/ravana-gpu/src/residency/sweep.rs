//! Letting PC textures go. A texture whose views now show the guard goes
//! once the GPU has passed the work submitted until then. A texture whose
//! first held page has been unmapped for six seconds, and that no view or
//! copy used for as long, was streamed out by the game: it goes, and comes
//! back when its memory does. While textures wait for room and what Ravana
//! holds is over the line, textures no view or copy used for ten seconds
//! give up their larger levels for small ones, the least lately used
//! first, until what Ravana holds is back a twentieth of the budget under
//! the line. When the card stays over its budget, textures go until then:
//! first those whose memory is unmapped, then those in the emptiest
//! blocks, as only empty blocks give memory back, the least lately used
//! first.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use super::residence::{Residence, Why};
use crate::directory::{PAGE, PAGE_BITS};
use crate::texture::HostTexture;
use crate::timeline::Stamp;
use crate::vram::Shelf;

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

/// Milliseconds a texture goes unused before it may give up its larger
/// levels for room.
const IDLE_MS: u64 = 10_000;

/// Milliseconds between passes that shrink idle textures for room.
const SHRINK_EVERY_MS: u64 = 1000;

/// The most bytes shrinking frees in one pass.
const MOST_SHRUNK: u64 = 256 << 20;

/// The fewest bytes a texture takes for shrinking it to be worth a fill.
const LEAST_SHRUNK: u64 = 1 << 20;

/// Milliseconds between reports of textures let go to make room.
const REPORT_MS: u64 = 5000;

/// Milliseconds between censuses of how the textures the GPU writes share
/// the console's memory.
const SHARING_MS: u64 = 15_000;

/// When the last of those censuses was taken, in milliseconds.
static SHARING_AT: AtomicU64 = AtomicU64::new(0);

/// The residences of textures the GPU writes, noted while the census of
/// how they share the console's memory is on.
static WRITTEN: Mutex<Vec<Weak<Residence>>> = Mutex::new(Vec::new());

/// Textures let go, with the work the GPU passes before they may go.
static RETIRED: Mutex<Vec<(Vec<Arc<HostTexture>>, Stamp)>> = Mutex::new(Vec::new());

/// Frames presented after the game lets a texture go before it is retired:
/// the game may destroy a resource and still submit work it recorded that
/// reads its memory, which on the console stays the game's.
const GRACE_FRAMES: u64 = 2;

/// Textures of resources the game let go, with the frame they were let go
/// in, waiting for [`GRACE_FRAMES`] to pass before they are retired.
static RELEASED: Mutex<Vec<(Vec<Arc<HostTexture>>, u64)>> = Mutex::new(Vec::new());

/// Residences that hold PC textures, and where the sweep goes on from.
static LISTED: Mutex<(Vec<Weak<Residence>>, usize)> = Mutex::new((Vec::new(), 0));

/// When the card was first seen over its budget in a row of samples, in
/// milliseconds plus 1; 0 while it is not.
static OVER_SINCE: AtomicU64 = AtomicU64::new(0);

/// When idle textures last shrank for room, in milliseconds plus 1.
static SHRUNK_AT: AtomicU64 = AtomicU64::new(0);

/// When textures let go to make room were last reported, in milliseconds
/// plus 1.
static REPORTED: AtomicU64 = AtomicU64::new(0);

/// Textures retired, and their bytes, since the start.
static RETIRED_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Lets `textures` go once the GPU has passed `stamp`.
pub(crate) fn retire(textures: Vec<Arc<HostTexture>>, stamp: &Stamp) {
    if textures.is_empty() {
        return;
    }
    RETIRED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((textures, *stamp));
}

/// Lets `textures` go, of a resource the game let go: once
/// [`GRACE_FRAMES`] frames have been presented, and the GPU has then passed
/// the work submitted until then.
pub(super) fn retire_released(textures: Vec<Arc<HostTexture>>) {
    if textures.is_empty() {
        return;
    }
    RELEASED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((textures, crate::vram::frames()));
}

/// Retires the released textures whose grace frames have passed.
fn release_graced() {
    let now = crate::vram::frames();
    let graced: Vec<Arc<HostTexture>> = {
        let mut released = RELEASED.lock().unwrap_or_else(PoisonError::into_inner);
        if released.is_empty() {
            return;
        }
        let (graced, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut *released)
            .into_iter()
            .partition(|&(_, frame)| now >= frame + GRACE_FRAMES);
        *released = waiting;
        graced
            .into_iter()
            .flat_map(|(textures, _)| textures)
            .collect()
    };
    retire(graced, &Stamp::now());
}

/// Lets go of the textures whose stamp the GPU has passed, outside the
/// lock; whether any are left waiting.
pub(super) fn retire_passed() -> bool {
    release_graced();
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
    !RELEASED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
        || !RETIRED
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

/// The next residences to look at, at most `count` and each once, the
/// sweep's place moved on past them and those gone dropped from the list.
/// No residence's lock is taken under the list's: they take the list's
/// under theirs.
fn next(count: usize) -> Vec<Arc<Residence>> {
    let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    let (all, at) = &mut *listed;
    let mut taken = Vec::new();
    let mut looked = 0;
    let most = count.min(all.len());
    while looked < most && !all.is_empty() {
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

/// Whether the census of how the textures the GPU writes share the
/// console's memory is on: while `textures=debug` is.
fn sharing_on() -> bool {
    tracing::enabled!(target: "textures", tracing::Level::DEBUG)
}

/// Notes `residence`, of a texture the GPU writes, for [`sharing`], while
/// the census is on.
pub(super) fn note_written(residence: &Arc<Residence>) {
    if sharing_on() {
        WRITTEN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::downgrade(residence));
    }
}

/// Logs, at most every [`SHARING_MS`] and only while `textures=debug` is
/// on, how the textures the GPU writes lie in the console's memory: their
/// console bytes, the bytes of the distinct pages under them, which is all
/// they would take on the card if those sharing pages shared its memory,
/// the bytes of pages more than one of them lies on, and the card's bytes
/// they take now.
pub(super) fn sharing(now: u64) {
    let due = SHARING_AT
        .load(Ordering::Relaxed)
        .saturating_add(SHARING_MS);
    if !sharing_on() || now < due {
        return;
    }
    SHARING_AT.store(now, Ordering::Relaxed);
    let written: Vec<Arc<Residence>> = {
        let mut noted = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        noted.retain(|residence| residence.strong_count() > 0);
        noted.iter().filter_map(Weak::upgrade).collect()
    };
    let directory = crate::title::title().directory();
    let mut pages: HashMap<u64, u32> = HashMap::new();
    let (mut textures, mut console, mut card, mut unmapped) = (0_u64, 0_u64, 0_u64, 0_u64);
    for residence in written {
        let Some((address, bytes, held)) = residence.written_extent() else {
            continue;
        };
        if bytes == 0 {
            continue;
        }
        textures += 1;
        console += bytes;
        card += held;
        for page in address >> PAGE_BITS..=(address + bytes - 1) >> PAGE_BITS {
            match directory.entry(usize::try_from(page).unwrap_or(usize::MAX)) {
                0 => unmapped += 1,
                entry => *pages.entry(entry).or_default() += 1,
            }
        }
    }
    let shared = pages.values().filter(|&&count| count > 1).count() as u64;
    tracing::debug!(
        target: "textures",
        textures,
        console_mib = console >> 20,
        distinct_mib = (pages.len() as u64 * PAGE) >> 20,
        shared_mib = (shared * PAGE) >> 20,
        unmapped_mib = (unmapped * PAGE) >> 20,
        card_mib = card >> 20,
        "how the textures the GPU writes share the console's memory"
    );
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

/// One sweep at `now` milliseconds: lets streamed-out textures go, shrinks
/// idle ones while textures wait for room over the line, and lets textures
/// go to make room while the card has been over its budget for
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
        shrink_idle(now, card.budget);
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

/// The bytes what Ravana holds, with the room kept for render targets, is
/// over a twentieth of the budget `budget` under the line, at most `most`.
fn excess(budget: u64, most: u64) -> u64 {
    let figures = super::room::figures();
    let goal = super::room::line(budget).saturating_sub(budget / 20);
    (figures.held + figures.reserve)
        .saturating_sub(goal)
        .min(most)
}

/// While textures wait for room and what Ravana holds is over the line,
/// once every [`SHRINK_EVERY_MS`]: textures of [`LEAST_SHRUNK`] or more
/// unused for [`IDLE_MS`] give up their larger levels, the least lately
/// used first, until that frees [`excess`], at most [`MOST_SHRUNK`].
fn shrink_idle(now: u64, budget: u64) {
    let last = SHRUNK_AT.load(Ordering::Relaxed);
    if super::queued() == 0 || (last != 0 && now + 1 < last + SHRINK_EVERY_MS) {
        return;
    }
    let figures = super::room::figures();
    if budget == 0 || figures.held + figures.reserve <= figures.line {
        return;
    }
    SHRUNK_AT.store(now + 1, Ordering::Relaxed);
    let mut wanted = excess(budget, MOST_SHRUNK);
    let idle_before = now.saturating_sub(IDLE_MS);
    let mut idle: Vec<(u64, Arc<Residence>)> = every()
        .into_iter()
        .filter_map(|residence| {
            let look = residence.victim(now)?;
            (look.used <= idle_before && look.bytes >= LEAST_SHRUNK)
                .then_some((look.used, residence))
        })
        .collect();
    idle.sort_by_key(|&(used, _)| used);
    for (_, residence) in idle {
        if wanted == 0 {
            break;
        }
        wanted = wanted.saturating_sub(residence.shrink(now, idle_before));
    }
}

/// Bytes free in each block of the shelves of textures that may be let
/// go, by shelf and the block's place.
fn free_blocks() -> [(Shelf, Vec<u64>); 2] {
    [Shelf::Plain, Shelf::SmallPlain].map(|shelf| (shelf, crate::vram::free_by_block(shelf)))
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
    let free = free_blocks();
    let free_in = |(shelf, block): (Shelf, usize)| {
        free.iter()
            .find(|(of, _)| *of == shelf)
            .and_then(|(_, blocks)| blocks.get(block).copied())
    };
    let mut victims: Vec<(bool, u64, u64, Arc<Residence>)> = every()
        .into_iter()
        .filter_map(|residence| {
            let look = residence.victim(now)?;
            let block_free = look.block.and_then(free_in).unwrap_or(crate::vram::BLOCK);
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
