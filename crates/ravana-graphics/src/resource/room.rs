//! The card's memory for the copies of the title's textures, spec 07 3.13
//! and 3.14 at their plainest: the line the card is kept under, and the
//! sweep, at most once a second as a submission starts, that lets copies
//! of game-filled textures go once they have stood idle long enough,
//! sooner and more of them the nearer the card's use is to the line. A
//! copy goes only when its texture alone holds it: no list, slot or
//! upload names it, and nothing the card wrote is in it. A texture whose
//! copy went makes it again at its next use and is uploaded again. Each
//! sweep also notes whether the card has room for more copies, for the
//! passes that make them ahead of draws.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use ravana_core::switches::Number;

use super::copies;
use crate::host::Host;

/// The share of the budget the line stands at, when set: 50 to 97.
static ROOM_PERCENT: Number = Number::new("RAVANA_TEXTURE_ROOM_PERCENT");

/// The least room kept under the budget: 768 MiB.
const KEPT: u64 = 768 << 20;

/// The time between sweeps, in milliseconds.
const EVERY_MS: u64 = 1_000;

/// The frames a copy must also have stood idle.
const IDLE_FRAMES: u64 = 4;

/// When the last sweep ran, in milliseconds since the first.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Copies let go so far, and their bytes.
static GONE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether the card's use was under the line at the last sweep.
static ROOM: AtomicBool = AtomicBool::new(true);

/// Whether the card had room for more copies of the title's textures when
/// a sweep last read its memory: its use under the line; yes until a
/// sweep has read it.
pub fn has_room() -> bool {
    ROOM.load(Ordering::Relaxed)
}

/// Whether a card using `used` bytes of `budget` has room for more
/// copies: under the line, or with no budget known.
pub fn room_at(used: u64, budget: u64, percent: Option<i64>) -> bool {
    budget == 0 || used < line(budget, percent)
}

/// Whether the PC's memory the card reads had room for copies at the last
/// sweep.
static PC_ROOM: AtomicBool = AtomicBool::new(false);

/// Whether the PC's memory the card reads had room for copies when a
/// sweep last read its figures, spec 07 3.13's PC room; no until a sweep
/// has read them.
pub fn pc_has_room() -> bool {
    PC_ROOM.load(Ordering::Relaxed)
}

/// Whether `used` bytes of a shared `budget` leave the PC's memory room
/// for copies: a budget known and under three quarters of it used.
pub fn pc_room_at(used: u64, budget: u64) -> bool {
    budget > 0 && used < budget / 4 * 3
}

/// The most bytes of copies one sweep sends back to the card.
const BACK_PER_SWEEP: u64 = 64 << 20;

/// How long, in milliseconds, a copy in the PC's memory stands idle
/// before it goes back to the card.
const BACK_IDLE_MS: u64 = 2_000;

/// The room a sweep may give copies going back to the card from the PC's
/// memory with the card at `used` of `budget`: what is left under its
/// line, at most 64 MiB; none at or over the line or with no budget.
pub fn back_room(used: u64, budget: u64, percent: Option<i64>) -> u64 {
    if budget == 0 {
        return 0;
    }
    line(budget, percent)
        .saturating_sub(used)
        .min(BACK_PER_SWEEP)
}

/// Milliseconds since the first time anything here asked.
pub fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The line copies are kept under for `budget` bytes: with
/// `RAVANA_TEXTURE_ROOM_PERCENT` that share of it, 50 to 97; otherwise the
/// budget less the larger of 768 MiB and a twentieth, never under nine
/// tenths of it.
pub fn line(budget: u64, percent: Option<i64>) -> u64 {
    if let Some(percent) = percent {
        let percent = u64::try_from(percent.clamp(50, 97)).unwrap_or(90);
        return budget / 100 * percent;
    }
    let kept = budget.saturating_sub(KEPT.max(budget / 20));
    kept.max(budget / 10 * 9)
}

/// The idle time in milliseconds and the bytes to let go at most of a
/// sweep with the card's use at `used` of `budget`, spec 07 3.14 step 5.2:
/// with a step a hundredth of the budget and the aim five steps under the
/// line, ten minutes and no cap under the line less two steps, five
/// seconds and down to the aim under the line and five steps, a second
/// and a half and down to the aim above; five seconds and no cap without
/// a budget.
pub fn terms(used: u64, budget: u64, percent: Option<i64>) -> (u64, Option<u64>) {
    if budget == 0 {
        return (5_000, None);
    }
    let line = line(budget, percent);
    let step = budget / 100;
    let aim = line.saturating_sub(5 * step);
    if used < line.saturating_sub(2 * step) {
        (600_000, None)
    } else if used < line + 5 * step {
        (5_000, Some(used.saturating_sub(aim)))
    } else {
        (1_500, Some(used.saturating_sub(aim)))
    }
}

/// Sweeps the copies as a submission starts, at most once a second: the
/// card's figures give the idle time and the cap, and copies are let go
/// as [`sweep_with`] says; with room under the line, idle copies in the
/// PC's memory go too, to be made on the card at their next use, spec 07
/// 3.14 step 7; and windows on title memory idle as long as the PC's free
/// memory allows go, spec 01 3.18. A line told when any went.
pub fn sweep(host: &Host) {
    let now = now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + EVERY_MS
        || LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let memory = host.adapter().and_then(crate::video::video_memory);
    if let Some(memory) = memory {
        let room = room_at(memory.used, memory.budget, ROOM_PERCENT.get());
        ROOM.store(room, Ordering::Relaxed);
        let pc_room = pc_room_at(memory.shared_used, memory.shared_budget);
        PC_ROOM.store(pc_room, Ordering::Relaxed);
    }
    let frame = crate::queue::presents();
    let (idle, cap) = memory.map_or((5_000, None), |memory| {
        terms(memory.used, memory.budget, ROOM_PERCENT.get())
    });
    let (count, bytes) = sweep_with(now, frame, idle, cap);
    if count > 0 {
        let total = GONE[0].fetch_add(count, Ordering::Relaxed) + count;
        GONE[1].fetch_add(bytes, Ordering::Relaxed);
        tracing::info!(target: "d3d12", count, mib = bytes >> 20, idle_ms = idle, total, used_mib = memory.map_or(0, |memory| memory.used >> 20), budget_mib = memory.map_or(0, |memory| memory.budget >> 20), "idle copies of the title's textures let go");
    }
    let room = memory.map_or(0, |memory| {
        back_room(memory.used, memory.budget, ROOM_PERCENT.get())
    });
    if room > 0 {
        let before = now.saturating_sub(BACK_IDLE_MS);
        let (count, bytes) = copies::back_to_card(before, frame.saturating_sub(IDLE_FRAMES), room);
        if count > 0 {
            tracing::info!(target: "d3d12", count, mib = bytes >> 20, "copies in the PC's memory let go to be made on the card again");
        }
    }
    let available = ravana_sys::memory::status().map_or(0, |status| status.available_physical);
    let idle = crate::memory::table::idle_ms(available);
    let (count, bytes) = crate::memory::table::sweep_windows(now, frame, idle);
    if count > 0 {
        let windows = WINDOWS_GONE.fetch_add(count, Ordering::Relaxed) + count;
        tracing::info!(target: "d3d12", count, kib = bytes >> 10, idle_ms = idle, windows, "idle windows on title memory let go");
    }
}

/// Windows on title memory let go so far.
static WINDOWS_GONE: AtomicU64 = AtomicU64::new(0);

/// Lets go of the copies of game-filled textures idle `idle` milliseconds
/// and four frames at time `now` and frame `frame`, oldest first until
/// `cap` bytes went when there is one: the copies let go and their bytes.
pub fn sweep_with(now: u64, frame: u64, idle: u64, cap: Option<u64>) -> (u64, u64) {
    let mut idle_copies = copies::idle(now.saturating_sub(idle), frame.saturating_sub(IDLE_FRAMES));
    idle_copies.sort_by_key(|(_, copy)| copy.used());
    let mut gone = (0, 0);
    for (resource, copy) in idle_copies {
        if cap.is_some_and(|cap| gone.1 >= cap) {
            break;
        }
        let bytes = copy.bytes();
        if unsafe { copies::let_go(resource, copy) } {
            gone.0 += 1;
            gone.1 += bytes;
        }
    }
    gone
}
